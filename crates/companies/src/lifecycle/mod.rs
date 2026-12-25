//! The company lifecycle: every status change of a company, for every path
//! that makes one (owner rulings Q4 and Q5; W4-COM-3, W4-COM-9, W4-COM-10).
//!
//! | From | To | Function | Who |
//! |---|---|---|---|
//! | (none) | `pending` | [`register`] | the user (`register/`) |
//! | `rejected` | `pending` | [`resubmit`] | the owner (`register/` PATCH) |
//! | `pending`, `rejected` | `verified`, `rejected` | [`decide`] | Admins (`verify/{id}/`) |
//! | `verified` | `deactivated` | [`deactivate()`] | the owner, Admins, a role removal |
//! | `deactivated` | `verified` | [`reactivate`] | Admins |
//! | any | `verified` | [`roles::grant`] | a Company role grant (refuses rejected and deactivated) |
//! | `verified` | `deactivated` | [`roles::revoke`] | a Company role removal |
//!
//! Each runs in the caller's transaction, writes its audit row and its
//! notifications through the caller's [`Outbox`], and links the company's
//! organisation on verification ([`org`]). The caller commits, then drops
//! the owner's cached roles (`Permissions::invalidate`) when a verification
//! wrote a role link.

pub mod deactivate;
pub mod org;
pub mod roles;

pub use deactivate::{By, deactivate};

use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::audit::{self, Action, Entry};
use platform::envelope::{ApiError, ApiResult};
use platform::sql::{Arg, execute};
use platform::time::{now_micros, py_isoformat_utc, whole_second};
use serde_json::json;
use sqlx::MySqlConnection;

use crate::form::Clean;

/// `system_action_log.entity_name` of company rows.
pub const ENTITY: &str = "company";

/// Refusals of [`decide`].
pub const ALREADY_VERIFIED: &str = "Company is already verified.";
/// A deactivated company is reactivated, not verified again (W4-COM-30).
pub const IS_DEACTIVATED: &str = "This company is deactivated. Reactivate it instead.";

/// A company row read `FOR UPDATE` for a transition.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Locked {
    /// `id`.
    pub id: String,
    /// `name`.
    pub name: String,
    /// `slug`.
    pub slug: String,
    /// `status`, lower case as stored.
    pub status: String,
    /// The owner.
    pub company_user_id: String,
    /// `org_id`.
    pub org_id: Option<String>,
    /// `district_id`, for a new organisation.
    pub district_id: Option<String>,
    /// `verification_document_url`.
    pub verification_document_url: Option<String>,
}

const LOCK: &str = "SELECT id, name, slug, status, company_user_id, org_id, district_id, verification_document_url
    FROM company";

/// The company `id`, locked.
///
/// # Errors
/// A failed query.
pub async fn lock(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Locked>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{LOCK} WHERE id = ? FOR UPDATE"))).bind(id).fetch_optional(conn).await
}

/// The company `user_id` owns, locked.
///
/// # Errors
/// A failed query.
pub async fn lock_owned(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<Locked>> {
    let sql = format!("{LOCK} WHERE company_user_id = ? ORDER BY created_at, id LIMIT 1 FOR UPDATE");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(conn).await
}

impl Locked {
    /// `status` compared the way MySQL's collation compares it.
    pub fn is(&self, status: &str) -> bool {
        self.status.eq_ignore_ascii_case(status)
    }
}

/// A company notification: `{company_name}` filled, about the company.
pub fn notice<'a>(kind: Kind, to: Audience<'a>, c: &'a Locked, occurrence: &'a str, actor: &'a str) -> Dispatch<'a> {
    Dispatch::new(kind, to, json!({"company_name": c.name})).about(&c.id).occurrence(occurrence).by(actor)
}

/// The audit row of a status change of `c`.
fn status_entry<'a>(action: Action, c: &'a Locked, actor: &'a str, to: &str, remarks: Option<String>) -> Entry<'a> {
    Entry {
        action,
        actor_id: actor,
        subject_id: Some(&c.company_user_id),
        ig_id: None,
        entity_name: ENTITY,
        entity_id: &c.id,
        old_data: Some(json!({"status": c.status})),
        new_data: Some(json!({"status": to})),
        remarks,
    }
}

/// Registers a pending company for `user_id` with the clean fields and
/// `slug`, and tells the Admins; returns its id.
///
/// # Errors
/// A failed write; a name or slug taken meanwhile is the name refusal.
pub async fn register(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    user_id: &str,
    clean: &Clean,
    slug: &str,
) -> ApiResult<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    let (mut terms, mut args) = clean.assignments();
    terms.extend(
        ["id = ?", "company_user_id = ?", "status = 'pending'", "slug = ?", "verification_requested_at = ?"]
            .map(String::from),
    );
    terms.extend(["created_at = ?", "updated_at = ?", "updated_by = ?"].map(String::from));
    args.extend([
        Arg::Str(id.clone()),
        Arg::Str(user_id.to_owned()),
        Arg::Str(slug.to_owned()),
        // `verification_requested_at` is Django's whole second; the stamps are
        // `auto_now_add` / `auto_now`.
        Arg::Time(whole_second(now)),
        Arg::Time(now),
        Arg::Time(now),
        Arg::Str(user_id.to_owned()),
    ]);
    execute(conn, format!("INSERT INTO company SET {}", terms.join(", ")), args).await.map_err(taken)?;
    let name = clean.text("name").unwrap_or_default();
    let d = Dispatch::new(Kind::AdminCompanyPending, Audience::Admins, json!({"company_name": name}))
        .about(&id)
        .by(user_id);
    out.dispatch(conn, &d).await?;
    Ok(id)
}

/// A duplicate name or slug as the name refusal; anything else as a 500.
pub fn taken(e: sqlx::Error) -> ApiError {
    if e.as_database_error().is_some_and(sqlx::error::DatabaseError::is_unique_violation) {
        let mut errors = platform::form::Errors::default();
        errors.add("name", crate::form::NAME_TAKEN);
        errors.into_message_error()
    } else {
        ApiError::from(e)
    }
}

/// A rejected registration edited by its owner goes back to review: status
/// `pending`, the reason cleared, the Admins told again.
///
/// # Errors
/// A failed write.
pub async fn resubmit(conn: &mut MySqlConnection, out: &mut Outbox, c: &Locked, actor: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE company SET status = 'pending', rejection_reason = NULL WHERE id = ?")
        .bind(&c.id)
        .execute(&mut *conn)
        .await?;
    let occurrence = format!("resubmitted:{}", py_isoformat_utc(whole_second(now_micros())));
    out.dispatch(conn, &notice(Kind::AdminCompanyPending, Audience::Admins, c, &occurrence, actor)).await?;
    Ok(())
}

/// An Admin's decision on a registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Verify: the document must be on file.
    Verify,
    /// Reject with a reason.
    Reject(String),
}

/// `verify/{id}/`: verifies (linking the organisation, the owner's
/// membership and Company role) or rejects `c`, audits it and tells the
/// owner.
///
/// # Errors
/// 400 for a verified or deactivated company, or a verification without a
/// document; a failed write.
pub async fn decide(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    c: &Locked,
    actor: &str,
    d: &Decision,
) -> ApiResult<()> {
    if c.is("verified") {
        return Err(ApiError::bad(ALREADY_VERIFIED));
    }
    if c.is("deactivated") {
        return Err(ApiError::bad(IS_DEACTIVATED));
    }
    let now = now_micros();
    let (kind, to, remarks) = match d {
        Decision::Verify => {
            if c.verification_document_url.as_deref().is_none_or(str::is_empty) {
                return Err(non_field(
                    "This company has not submitted a verification document and cannot be verified.",
                ));
            }
            verify_row(conn, c, actor).await?;
            (Kind::CompanyVerified, "verified", None)
        }
        Decision::Reject(reason) => {
            sqlx::query(
                "UPDATE company SET status = 'rejected', rejection_reason = ?, updated_by = ?, updated_at = ? WHERE id = ?",
            )
            .bind(reason)
            .bind(actor)
            .bind(now)
            .bind(&c.id)
            .execute(&mut *conn)
            .await?;
            (Kind::CompanyRejected, "rejected", Some(reason.clone()))
        }
    };
    audit::record(conn, status_entry(Action::CompanyVerify, c, actor, to, remarks)).await?;
    let occurrence = py_isoformat_utc(whole_second(now_micros()));
    out.dispatch(conn, &notice(kind, Audience::User(&c.company_user_id), c, &occurrence, actor)).await?;
    Ok(())
}

/// `CustomResponse(message=serializer.errors)` with one non-field error.
pub fn non_field(text: &str) -> ApiError {
    let mut e = platform::form::Errors::default();
    e.add("non_field_errors", text);
    e.into_message_error()
}

/// The verified state: status, verifier, the reason cleared, then the
/// organisation, membership and role links.
async fn verify_row(conn: &mut MySqlConnection, c: &Locked, actor: &str) -> sqlx::Result<()> {
    let now = now_micros();
    sqlx::query(
        "UPDATE company SET status = 'verified', verified_by = ?, verified_at = ?, rejection_reason = NULL,
                updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(actor)
    // Django's whole second; `updated_at` is `auto_now`.
    .bind(whole_second(now))
    .bind(actor)
    .bind(now)
    .bind(&c.id)
    .execute(&mut *conn)
    .await?;
    org::link(conn, c, actor).await?;
    Ok(())
}

/// `{id}/reactivate/`: a deactivated company is verified again, audited, and
/// its owner told. Revoked links and grants stay revoked, as in Django.
///
/// # Errors
/// A failed write.
pub async fn reactivate(conn: &mut MySqlConnection, out: &mut Outbox, c: &Locked, actor: &str) -> sqlx::Result<()> {
    let now = now_micros();
    sqlx::query(
        "UPDATE company SET status = 'verified', deleted_at = NULL, deleted_by = NULL, updated_by = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(actor)
    .bind(now)
    .bind(&c.id)
    .execute(&mut *conn)
    .await?;
    audit::record(conn, status_entry(Action::CompanyReactivated, c, actor, "verified", None)).await?;
    let occurrence = format!("reactivated:{}", py_isoformat_utc(now));
    out.dispatch(conn, &notice(Kind::CompanyReactivated, Audience::User(&c.company_user_id), c, &occurrence, actor))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locked(status: &str) -> Locked {
        Locked {
            id: "c".into(),
            name: "Acme".into(),
            slug: "acme".into(),
            status: status.into(),
            company_user_id: "u".into(),
            org_id: None,
            district_id: None,
            verification_document_url: None,
        }
    }

    #[test]
    fn statuses_compare_as_mysql_does() {
        assert!(locked("Verified").is("verified"));
        assert!(!locked("pending").is("verified"));
    }

    #[test]
    fn audit_rows_carry_both_states() {
        let c = locked("pending");
        let e = status_entry(Action::CompanyVerify, &c, "a", "verified", None);
        assert_eq!((e.old_data, e.new_data), (Some(json!({"status": "pending"})), Some(json!({"status": "verified"}))));
        assert_eq!((e.entity_name, e.subject_id), (ENTITY, Some("u")));
    }

    #[test]
    fn notices_name_the_company() {
        let c = locked("verified");
        let d = notice(Kind::CompanyVerified, Audience::User("u"), &c, "t1", "a");
        assert_eq!(d.dedupe_key().as_deref(), Some("COMPANY_VERIFIED:c:t1"));
    }
}
