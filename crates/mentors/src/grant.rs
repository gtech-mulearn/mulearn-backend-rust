//! The one way an application becomes an active mentor grant (Q2), used by
//! verify, the Admin assignment, company nomination and the roles routes.
//!
//! [`approve`] runs inside the caller's transaction, on an application row
//! the caller holds (locked or just inserted). It writes, in order:
//!
//! 1. the application: `APPROVED`, who verified it and when, and the
//!    interest groups it grants (W4-MEN-7: the requested list is stored;
//!    verify keeps the stored list through [`approve_as_stored`]);
//! 2. with [`Approve::supersede`], every other approved application of the
//!    same tier is revoked through [`crate::revoke`] with a "replaced by"
//!    note (Q3);
//! 3. the tier's grant (`scope_type` = tier, `scope_id` = organisation;
//!    none for `IG_MENTOR`, whose grants are its groups), reactivated when
//!    it exists;
//! 4. the mentor profile when there is none (W4-MEN-21);
//! 5. a verified, active Mentor role link (W4-MEN-5);
//! 6. the MENTOR IG links of every approved application and this
//!    application's `IG_MENTOR` grants;
//! 7. for `COMPANY_MENTOR` only, a verified link to the company's
//!    organisation (Q4: a campus mentor gets no College link, W4-MEN-8).
//!
//! Audit rows and notifications differ per route and stay with the caller.
//! The caller calls [`Changed::sync`] after the commit.

use platform::time::{now_micros, whole_second};
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::igs;
use crate::links::{self, Changed, Profile};
use crate::model::Tier;

/// One approval.
#[derive(Debug, Clone)]
pub struct Approve<'a> {
    /// The application, held by the caller.
    pub app_id: &'a str,
    /// The applicant.
    pub user_id: &'a str,
    /// The tier.
    pub tier: Tier,
    /// The organisation (Company and Campus tiers).
    pub org_id: Option<&'a str>,
    /// The interest groups the application grants.
    pub igs: &'a [String],
    /// Who approves.
    pub actor: &'a str,
    /// Revoke the user's other approved applications of this tier.
    pub supersede: bool,
}

/// The note on an application replaced by `new_id` on `date`
/// (`YYYY-MM-DD`).
///
/// ```
/// assert_eq!(
///     mentors::grant::superseded_note("2026-12-25", "a-2"),
///     "Affiliation changed and this application was superseded on 2026-12-25. Replaced by a-2."
/// );
/// ```
pub fn superseded_note(date: &str, new_id: &str) -> String {
    format!("Affiliation changed and this application was superseded on {date}. Replaced by {new_id}.")
}

/// The `preferred_ig_ids` text of a list: SQL NULL when empty, as Django
/// stores `ig_ids if ig_ids else None`.
///
/// ```
/// assert_eq!(mentors::grant::ig_json(&[]), None);
/// assert_eq!(mentors::grant::ig_json(&["a".into()]).as_deref(), Some(r#"["a"]"#));
/// ```
pub fn ig_json(igs: &[String]) -> Option<String> {
    (!igs.is_empty()).then(|| Value::from(igs.to_vec()).to_string())
}

/// The decision's UPDATE. With `store_igs` it also writes
/// `preferred_ig_ids` (bound third, after who verified it and when); without
/// it the stored list is left as it is.
///
/// ```
/// use mentors::grant::decision_sql;
/// assert!(decision_sql(true).contains("preferred_ig_ids = CAST(? AS JSON)"));
/// assert!(!decision_sql(false).contains("preferred_ig_ids"));
/// ```
pub fn decision_sql(store_igs: bool) -> &'static str {
    if store_igs {
        "UPDATE mentor_application SET status = 'APPROVED', verified_by_id = ?, verified_at = ?, \
         preferred_ig_ids = CAST(? AS JSON), updated_by_id = ?, updated_at = ? WHERE id = ?"
    } else {
        "UPDATE mentor_application SET status = 'APPROVED', verified_by_id = ?, verified_at = ?, \
         updated_by_id = ?, updated_at = ? WHERE id = ?"
    }
}

/// Approves the application, stores [`Approve::igs`] on it ([`ig_json`]:
/// Django's `ig_ids if ig_ids else None`) and gives every grant it carries.
/// See the module notes for the steps.
///
/// # Errors
/// A failed query.
pub async fn approve(conn: &mut MySqlConnection, a: &Approve<'_>) -> sqlx::Result<Changed> {
    give(conn, a, true).await
}

/// [`approve`], leaving the stored `preferred_ig_ids` as they are: verify
/// decides on the list the applicant stored (Django's
/// `MentorVerifySerializer` never assigns it, so a stored `[]` stays `[]`).
///
/// # Errors
/// A failed query.
pub async fn approve_as_stored(conn: &mut MySqlConnection, a: &Approve<'_>) -> sqlx::Result<Changed> {
    give(conn, a, false).await
}

/// The steps of [`approve`]; `store_igs` as in [`decision_sql`].
async fn give(conn: &mut MySqlConnection, a: &Approve<'_>, store_igs: bool) -> sqlx::Result<Changed> {
    // Django's `get_current_utc_time()`: whole seconds (no `auto_now` here).
    let now = whole_second(now_micros());
    let mut q = sqlx::query(decision_sql(store_igs)).bind(a.actor).bind(now);
    if store_igs {
        q = q.bind(ig_json(a.igs));
    }
    q.bind(a.actor).bind(now).bind(a.app_id).execute(&mut *conn).await?;
    let mut changed = Changed::user(a.user_id);
    if a.supersede {
        let others: Vec<(String,)> = sqlx::query_as(
            "SELECT id FROM mentor_application WHERE user_id = ? AND mentor_tier = ? AND status = 'APPROVED' \
             AND id <> ? ORDER BY id FOR UPDATE",
        )
        .bind(a.user_id)
        .bind(a.tier.as_str())
        .bind(a.app_id)
        .fetch_all(&mut *conn)
        .await?;
        let note = superseded_note(&now.format("%Y-%m-%d").to_string(), a.app_id);
        for (id,) in others {
            changed.merge(crate::revoke::revoke(conn, &id, a.actor, Some(&note)).await?);
        }
    }
    if a.tier != Tier::Ig {
        tier_grant(conn, a.app_id, a.tier, a.org_id, a.actor).await?;
    }
    links::upsert_profile(conn, a.user_id, a.actor, &Profile::default()).await?;
    links::hold_mentor_role(conn, a.user_id, a.actor).await?;
    let desired = igs::effective(conn, a.user_id, a.igs, Some(a.app_id)).await?;
    igs::set_links(conn, a.user_id, &desired, a.actor).await?;
    igs::set_grants(conn, a.app_id, a.igs, a.actor).await?;
    if a.tier == Tier::Company
        && let Some(org) = a.org_id
    {
        links::hold_org_link(conn, a.user_id, org, a.actor).await?;
    }
    Ok(changed)
}

/// The tier's own grant on the application: reactivated when it exists,
/// else created.
async fn tier_grant(
    conn: &mut MySqlConnection,
    app_id: &str,
    tier: Tier,
    org_id: Option<&str>,
    actor: &str,
) -> sqlx::Result<()> {
    let found: Option<String> = sqlx::query_scalar(
        "SELECT id FROM mentor_scope_grant WHERE application_id = ? AND scope_type = ? AND scope_id <=> ? \
         ORDER BY granted_at, id LIMIT 1",
    )
    .bind(app_id)
    .bind(tier.as_str())
    .bind(org_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = found {
        sqlx::query(
            "UPDATE mentor_scope_grant SET is_active = 1, revoked_by = NULL, revoked_at = NULL \
             WHERE id = ? AND is_active = 0",
        )
        .bind(id)
        .execute(conn)
        .await?;
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO mentor_scope_grant (id, scope_type, scope_id, is_active, granted_by, granted_at, application_id) \
         VALUES (?, ?, ?, 1, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(tier.as_str())
    .bind(org_id)
    .bind(actor)
    .bind(whole_second(now_micros()))
    .bind(app_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// A new application row (`MentorApplication.objects.create`).
#[derive(Debug, Clone)]
pub struct NewApplication<'a> {
    /// The applicant.
    pub user_id: &'a str,
    /// The tier.
    pub tier: Tier,
    /// The organisation.
    pub org_id: Option<&'a str>,
    /// The status it starts in.
    pub status: &'a str,
    /// `reason`.
    pub reason: Option<&'a str>,
    /// `preferred_ig_ids`; `None` stores NULL.
    pub igs: Option<&'a [String]>,
    /// Who created it.
    pub actor: &'a str,
    /// Days until a pending nomination or change request expires.
    pub expires_in_days: Option<i64>,
}

/// Inserts the application and returns its id.
///
/// # Errors
/// A failed insert.
pub async fn insert(conn: &mut MySqlConnection, n: &NewApplication<'_>) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    // Django's `get_current_utc_time()`: whole seconds (no `auto_now` here).
    let now = whole_second(now_micros());
    let expires = n.expires_in_days.map(|d| now + chrono::Duration::days(d));
    let igs = n.igs.map(|l| Value::from(l.to_vec()).to_string());
    sqlx::query(
        "INSERT INTO mentor_application (id, user_id, mentor_tier, org_id, status, reason, preferred_ig_ids, \
         nomination_expires_at, created_by_id, updated_by_id, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, CAST(? AS JSON), ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(n.user_id)
    .bind(n.tier.as_str())
    .bind(n.org_id)
    .bind(n.status)
    .bind(n.reason)
    .bind(igs)
    .bind(expires)
    .bind(n.actor)
    .bind(n.actor)
    .bind(now)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_and_lists_are_django_shaped() {
        assert!(superseded_note("2026-01-02", "x").starts_with("Affiliation changed"));
        assert!(superseded_note("2026-01-02", "x").ends_with("Replaced by x."));
        assert_eq!(ig_json(&["a".into(), "b".into()]).as_deref(), Some(r#"["a","b"]"#));
    }

    #[test]
    fn the_decision_writes_the_list_only_when_asked() {
        let (store, keep) = (decision_sql(true), decision_sql(false));
        assert_eq!(store.matches('?').count(), 6, "actor, time, list, actor, time, id");
        assert_eq!(keep.matches('?').count(), 5, "actor, time, actor, time, id");
        for sql in [store, keep] {
            assert!(sql.contains("status = 'APPROVED'") && sql.ends_with("WHERE id = ?"), "{sql}");
        }
        assert!(!keep.contains("preferred_ig_ids"));
    }
}
