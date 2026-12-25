//! The company side of granting and removing the Company role (Django
//! dash_roles_serializer.py:388-453 and dash_roles_views.py:572-582), for
//! the roles crate to call in its own transaction (owner ruling Q4,
//! W4-COM-3, W4-COM-10).
//!
//! A grant creates a verified company for a user who has none, verifies a
//! pending one, and only links the organisation of a verified one. It
//! refuses a rejected registration (it goes back through review) and a
//! deactivated company (an Admin reactivates it): Django verified both
//! silently. Every verification links the organisation, the membership and
//! the role, writes the `COMPANY_VERIFY` audit row and tells the owner.
//! Removing the role deactivates the user's verified company.

use notify::dispatch::{Audience, Kind, Outbox};
use platform::audit::{self, Action};
use platform::envelope::{ApiError, ApiResult};
use platform::time::{now_micros, py_isoformat_utc};
use sqlx::MySqlConnection;

use super::{By, LOCK, Locked, deactivate, lock, notice, org, status_entry, taken, verify_row};

/// Refusal of a grant to a user whose registration was rejected.
pub const REJECTED: &str = "This user's company registration was rejected. It must be resubmitted and reviewed.";
/// Refusal of a grant to a user whose company is deactivated.
pub const DEACTIVATED: &str = "This user's company is deactivated. Reactivate it instead.";
/// The audit remark of a verification by a role grant.
pub const REMARKS: &str = "verified by Company role grant";

/// What a grant creates the company from when the user has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Registration<'a> {
    /// `company.name`.
    pub name: &'a str,
    /// `company.description`.
    pub description: &'a str,
}

/// What a grant did, with the company id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Granted {
    /// A new verified company.
    Created(String),
    /// The user's pending company, now verified.
    Verified(String),
    /// The user's company was verified already; its organisation is linked.
    AlreadyVerified(String),
}

/// What a grant does with the user's existing company in `status`.
///
/// ```
/// use companies::lifecycle::roles::{Step, step};
/// assert_eq!(step("Pending"), Ok(Step::Verify));
/// assert_eq!(step("verified"), Ok(Step::Link));
/// assert!(step("rejected").is_err());
/// ```
///
/// # Errors
/// The refusal text for a rejected or deactivated company.
pub fn step(status: &str) -> Result<Step, &'static str> {
    match status.to_ascii_lowercase().as_str() {
        "verified" => Ok(Step::Link),
        "rejected" => Err(REJECTED),
        "deactivated" => Err(DEACTIVATED),
        _ => Ok(Step::Verify),
    }
}

/// The steps of [`step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Verify the pending one.
    Verify,
    /// Link the verified one's organisation.
    Link,
}

/// The company side of giving `user_id` the Company role, as `actor`.
///
/// # Errors
/// 400 for a rejected or deactivated company or a name taken by another
/// company; a failed write.
pub async fn grant(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    user_id: &str,
    actor: &str,
    reg: &Registration<'_>,
) -> ApiResult<Granted> {
    let Some(c) = super::lock_owned(conn, user_id).await? else {
        let id = create(conn, user_id, actor, reg).await?;
        let c = lock(conn, &id).await?.ok_or(sqlx::Error::RowNotFound)?;
        verified(conn, out, &c, actor, true).await?;
        return Ok(Granted::Created(id));
    };
    match step(&c.status).map_err(ApiError::bad)? {
        Step::Link => {
            org::link(conn, &c, actor).await?;
            Ok(Granted::AlreadyVerified(c.id))
        }
        Step::Verify => {
            verified(conn, out, &c, actor, false).await?;
            Ok(Granted::Verified(c.id))
        }
    }
}

/// Inserts the pending company of a grant; returns its id.
async fn create(conn: &mut MySqlConnection, user_id: &str, actor: &str, reg: &Registration<'_>) -> ApiResult<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let slug = crate::slug::unique(conn, reg.name).await?;
    let now = now_micros();
    sqlx::query(
        "INSERT INTO company (id, name, description, slug, company_user_id, status, verification_requested_at,
                              created_at, updated_at, updated_by)
         VALUES (?, ?, ?, ?, ?, 'pending', ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(reg.name)
    .bind(reg.description)
    .bind(&slug)
    .bind(user_id)
    .bind(now)
    .bind(now)
    .bind(now)
    .bind(actor)
    .execute(&mut *conn)
    .await
    .map_err(taken)?;
    Ok(id)
}

/// Verifies `c` for a grant: the row and links, the audit row (no earlier
/// state when `created`) and the owner's notification.
async fn verified(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    c: &Locked,
    actor: &str,
    created: bool,
) -> ApiResult<()> {
    verify_row(conn, c, actor).await?;
    let mut entry = status_entry(Action::CompanyVerify, c, actor, "verified", Some(REMARKS.into()));
    if created {
        entry.old_data = None;
    }
    audit::record(conn, entry).await?;
    let occurrence = py_isoformat_utc(now_micros());
    out.dispatch(conn, &notice(Kind::CompanyVerified, Audience::User(&c.company_user_id), c, &occurrence, actor))
        .await?;
    Ok(())
}

/// The company side of removing `user_id`'s Company role, as `actor`:
/// deactivates their verified company; returns its id.
///
/// # Errors
/// A failed write.
pub async fn revoke(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    user_id: &str,
    actor: &str,
) -> sqlx::Result<Option<String>> {
    let sql =
        format!("{LOCK} WHERE company_user_id = ? AND status = 'verified' ORDER BY created_at, id LIMIT 1 FOR UPDATE");
    let found: Option<Locked> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(&mut *conn).await?;
    let Some(c) = found else { return Ok(None) };
    deactivate(conn, out, &c, actor, By::RoleRemoval).await?;
    Ok(Some(c.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_follow_the_status() {
        assert_eq!(step("pending"), Ok(Step::Verify));
        assert_eq!(step("VERIFIED"), Ok(Step::Link));
        assert_eq!(step("Rejected"), Err(REJECTED));
        assert_eq!(step("deactivated"), Err(DEACTIVATED));
    }
}
