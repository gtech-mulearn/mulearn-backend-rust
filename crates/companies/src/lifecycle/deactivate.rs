//! Deactivation (Django `_deactivate_company` and its three callers,
//! company_views.py:575-762, and the role removal of
//! dash_roles_views.py:572-582).
//!
//! The company becomes `deactivated` with `deleted_at`/`deleted_by`, and it
//! keeps no one acting for it: accepted co-admin links are revoked, pending
//! invitations cancelled (W4-COM-9), `COMPANY_MENTOR` grants on its
//! organisation revoked, open and pending collaborations withdrawn
//! (W4-COM-9) and its interest-group sponsorships cleared. Every path
//! writes the audit row and the notifications (W4-COM-10: the role removal
//! wrote neither).

use notify::dispatch::{Audience, Kind, Outbox};
use platform::audit::{self, Action};
use platform::sql::{Arg, query_in};
use platform::time::{now_micros, py_isoformat_utc, whole_second};
use sqlx::MySqlConnection;

use super::{Locked, notice, status_entry};

/// Who deactivates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The owner (`deactivate/`): delegates and Admins are told.
    Owner,
    /// An Admin (`{id}/deactivate/`): the owner and delegates are told.
    Admin,
    /// The owner's Company role was removed: the owner and delegates are told.
    RoleRemoval,
}

impl By {
    /// The audit remark (Django's for the owner and Admin paths).
    ///
    /// ```
    /// use companies::lifecycle::By;
    /// assert_eq!(By::Owner.remarks(), "deactivated (self-service by owner)");
    /// assert_eq!(By::Admin.remarks(), "deactivated by platform admin");
    /// ```
    pub fn remarks(self) -> &'static str {
        match self {
            Self::Owner => "deactivated (self-service by owner)",
            Self::Admin => "deactivated by platform admin",
            Self::RoleRemoval => "deactivated by Company role removal",
        }
    }

    /// The occurrence prefix of the notification to the people who lose
    /// access.
    ///
    /// ```
    /// assert_eq!(companies::lifecycle::By::Admin.occurrence(), "admin-triggered");
    /// ```
    pub fn occurrence(self) -> &'static str {
        match self {
            Self::Owner => "delegates",
            Self::Admin => "admin-triggered",
            Self::RoleRemoval => "role-removed",
        }
    }

    /// Whether the owner hears of it (not when they did it).
    pub fn tells_owner(self) -> bool {
        self != Self::Owner
    }
}

/// Deactivates the verified company `c` as `actor`; returns the users whose
/// accepted co-admin links were revoked.
///
/// # Errors
/// A failed write.
pub async fn deactivate(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    c: &Locked,
    actor: &str,
    by: By,
) -> sqlx::Result<Vec<String>> {
    let now = now_micros();
    // Django's `get_current_utc_time()` for what it sets itself: whole seconds.
    let at = whole_second(now);
    sqlx::query(
        "UPDATE company SET status = 'deactivated', deleted_at = ?, deleted_by = ?, updated_by = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(at)
    .bind(actor)
    .bind(actor)
    .bind(now)
    .bind(&c.id)
    .execute(&mut *conn)
    .await?;
    let links: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT id, user_id, status FROM company_admin_link
         WHERE company_id = ? AND status IN ('Accepted', 'Pending') ORDER BY created_at, id FOR UPDATE",
    )
    .bind(&c.id)
    .fetch_all(&mut *conn)
    .await?;
    let accepted: Vec<String> =
        links.iter().filter(|(_, _, s)| s.eq_ignore_ascii_case("accepted")).map(|(_, u, _)| u.clone()).collect();
    let link_ids: Vec<&str> = links.iter().map(|(id, _, _)| id.as_str()).collect();
    if !link_ids.is_empty() {
        let before = [Arg::Str(actor.to_owned()), Arg::Time(at), Arg::Str(actor.to_owned()), Arg::Time(now)];
        query_in(
            "UPDATE company_admin_link SET status = 'Revoked', revoked_by_id = ?, revoked_at = ?, updated_by = ?,
             updated_at = ? WHERE id IN ({ids})",
            &before,
            &link_ids,
        )
        .execute(&mut *conn)
        .await?;
    }
    if let Some(org) = &c.org_id {
        sqlx::query(
            "UPDATE mentor_scope_grant SET is_active = 0, revoked_by = ?, revoked_at = ?
             WHERE scope_type = 'COMPANY_MENTOR' AND scope_id = ? AND is_active = 1",
        )
        .bind(actor)
        .bind(at)
        .bind(org)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(
        "UPDATE company_collaboration SET status = 'WITHDRAWN', updated_by = ?, updated_at = ?
         WHERE company_id = ? AND status IN ('OPEN', 'PENDING')",
    )
    .bind(actor)
    .bind(now)
    .bind(&c.id)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE interest_group SET sponsor_company_id = NULL, sponsor_status = NULL, updated_by = ?, updated_at = ?
         WHERE sponsor_company_id = ?",
    )
    .bind(actor)
    .bind(at)
    .bind(&c.id)
    .execute(&mut *conn)
    .await?;
    let mut entry = status_entry(Action::CompanyDeactivated, c, actor, "deactivated", Some(by.remarks().into()));
    entry.old_data = Some(serde_json::json!({"status": "verified"}));
    audit::record(conn, entry).await?;
    tell(conn, out, c, actor, by, &accepted, &py_isoformat_utc(now)).await?;
    Ok(accepted)
}

/// The notifications of a deactivation at `at`.
async fn tell(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    c: &Locked,
    actor: &str,
    by: By,
    delegates: &[String],
    at: &str,
) -> sqlx::Result<()> {
    let mut losing: Vec<&str> = Vec::with_capacity(delegates.len() + 1);
    if by.tells_owner() {
        losing.push(&c.company_user_id);
    }
    losing.extend(delegates.iter().map(String::as_str));
    let occurrence = format!("{}:{at}", by.occurrence());
    if !losing.is_empty() {
        out.dispatch(conn, &notice(Kind::CompanyDeactivated, Audience::Users(losing), c, &occurrence, actor)).await?;
    }
    if by == By::Owner {
        let audit = format!("admin-audit:{at}");
        out.dispatch(conn, &notice(Kind::CompanyDeactivated, Audience::Admins, c, &audit, actor)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_path_has_its_remark_and_occurrence() {
        let all = [By::Owner, By::Admin, By::RoleRemoval];
        let remarks: std::collections::HashSet<&str> = all.iter().map(|b| b.remarks()).collect();
        let occurrences: std::collections::HashSet<&str> = all.iter().map(|b| b.occurrence()).collect();
        assert_eq!((remarks.len(), occurrences.len()), (3, 3));
        assert_eq!(By::RoleRemoval.remarks(), "deactivated by Company role removal");
        assert_eq!(By::Owner.occurrence(), "delegates");
        assert!(!By::Owner.tells_owner() && By::Admin.tells_owner() && By::RoleRemoval.tells_owner());
    }
}
