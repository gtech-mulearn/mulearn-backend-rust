//! `POST assign-mentor/` (Django's `AssignCampusMentorAPI`): a Campus Lead or Lead Enabler nominates a
//! current member of their college as its Campus Mentor.
//!
//! The nomination is a `PENDING` `CAMPUS_MENTOR` application for the college that expires in
//! [`EXPIRES_DAYS`] days and still needs an admin's approval, the student's mentor profile when they have
//! none, and a notification to the student; all in one transaction under the caller's and the student's row
//! locks, so a double click nominates once. Django wrote the notification outside any transaction and
//! swallowed its errors. The nomination is audited (`CAMPUS_ROLE_GRANT`, W3-CMP-7); it changes no role, so
//! no role cache or Discord update follows.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::Duration;
use notify::write::{Note, Outbox};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::permission::Permission;
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

use super::{members, truthy};
use crate::CampusState;
use crate::college::own_college;

/// Django's 400 without a μID.
pub const NO_MUID: &str = "muid is required";
/// Django's 400 for an unknown, suspended or erased account.
pub const NO_STUDENT: &str = "Student not found";
/// Django's 400 for someone who is not a current member of the college.
pub const NOT_MEMBER: &str = "Student is not a member of your campus";
/// Django's 400 for a student with a pending or approved nomination, or an active grant, for the college.
pub const ALREADY: &str = "Student is already a Campus Mentor or has a pending request";
/// Django's success text.
pub const DONE: &str = "Student successfully nominated as a Campus Mentor";
/// Days a nomination waits for an admin.
pub const EXPIRES_DAYS: i64 = 14;

/// Whether the student (bound twice) has a pending or approved `CAMPUS_MENTOR` application for the
/// college, or an active `CAMPUS_MENTOR` grant for it (each bound once, in that order).
pub const EXISTING: &str = "SELECT EXISTS (SELECT 1 FROM mentor_application a WHERE a.user_id = ? \
     AND a.mentor_tier = 'CAMPUS_MENTOR' AND a.org_id = ? AND a.status IN ('PENDING', 'APPROVED')) \
     OR EXISTS (SELECT 1 FROM mentor_scope_grant g JOIN mentor_application ga ON ga.id = g.application_id \
     WHERE ga.user_id = ? AND g.scope_type = 'CAMPUS_MENTOR' AND g.scope_id = ? AND g.is_active = 1)";

/// The reason Django wrote on a nomination by `actor`.
///
/// ```
/// assert_eq!(campus::manage::mentor::reason("u-1"), "Nominated by campus lead u-1.");
/// ```
pub fn reason(actor: &str) -> String {
    format!("Nominated by campus lead {actor}.")
}

/// The notification's text for a nomination at `college_title`.
///
/// ```
/// assert_eq!(
///     campus::manage::mentor::description("W3 College"),
///     "You have been nominated as a Campus Mentor for W3 College. Awaiting admin approval."
/// );
/// ```
pub fn description(college_title: &str) -> String {
    format!("You have been nominated as a Campus Mentor for {college_title}. Awaiting admin approval.")
}

/// Writes the student's mentor profile when they have none (Django's `get_or_create`; the student's row
/// is locked, so two nominations do not both write one).
async fn ensure_profile(conn: &mut MySqlConnection, student: &str, actor: &str) -> sqlx::Result<()> {
    let now = now_micros();
    sqlx::query(
        "INSERT INTO user_mentor (id, user_id, is_active, created_by, updated_by, created_at, updated_at) \
         SELECT ?, ?, 1, ?, ?, ?, ? FROM DUAL WHERE NOT EXISTS (SELECT 1 FROM user_mentor WHERE user_id = ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(student)
    .bind(actor)
    .bind(actor)
    .bind(now)
    .bind(now)
    .bind(student)
    .execute(conn)
    .await?;
    Ok(())
}

/// `POST assign-mentor/`.
pub async fn nominate(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CampusManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let muid = truthy(&body, "muid").ok_or_else(|| ApiError::bad(NO_MUID))?;
    let college = own_college(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let student = members::active_by_muid(&mut conn, &muid).await?.ok_or_else(|| ApiError::bad(NO_STUDENT))?;
    drop(conn);
    let mut tx = st.core.pool.begin().await?;
    platform::db::lock_users(&mut tx, &[user.id(), student.as_str()]).await?;
    if !platform::db::is_active(&mut *tx, &student).await? {
        return Err(ApiError::bad(NO_STUDENT));
    }
    if !members::is_current(&mut tx, &college, &student).await? {
        return Err(ApiError::bad(NOT_MEMBER));
    }
    let existing: bool = sqlx::query_scalar(EXISTING)
        .bind(&student)
        .bind(&college)
        .bind(&student)
        .bind(&college)
        .fetch_one(&mut *tx)
        .await?;
    if existing {
        return Err(ApiError::bad(ALREADY));
    }
    ensure_profile(&mut tx, &student, user.id()).await?;
    let (id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
    sqlx::query(
        "INSERT INTO mentor_application (id, user_id, mentor_tier, org_id, status, reason, nomination_expires_at, \
         created_by_id, updated_by_id, created_at, updated_at) VALUES (?, ?, 'CAMPUS_MENTOR', ?, 'PENDING', ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&student)
    .bind(&college)
    .bind(reason(user.id()))
    .bind(now + Duration::days(EXPIRES_DAYS))
    .bind(user.id())
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let title: String =
        sqlx::query_scalar("SELECT title FROM organization WHERE id = ?").bind(&college).fetch_one(&mut *tx).await?;
    let url = format!("{}/dashboard/mentor/status/", st.core.settings.fr_domain_name);
    let text = description(&title);
    let note = Note {
        title: "Campus Mentor Nomination Received",
        description: &text,
        button: Some("View"),
        url: Some(&url),
        created_by: user.id(),
    };
    let mut outbox = Outbox::new();
    outbox.personal(&mut tx, &[student.as_str()], &note).await?;
    let entry = Entry {
        action: Action::CampusRoleGrant,
        actor_id: user.id(),
        subject_id: Some(&student),
        ig_id: None,
        entity_name: "mentor_application",
        entity_id: &id,
        old_data: None,
        new_data: Some(json!({"role": "CAMPUS_MENTOR", "status": "PENDING", "college": college})),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    outbox.commit(tx, &st.core.django_cache).await?;
    Ok(envelope::ok_message(DONE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nomination_is_blocked_by_an_open_application_or_a_live_grant_for_the_college() {
        assert_eq!(EXISTING.matches('?').count(), 4);
        assert!(EXISTING.contains("a.status IN ('PENDING', 'APPROVED')"));
        assert!(EXISTING.contains("g.scope_id = ? AND g.is_active = 1"));
        assert_eq!(EXPIRES_DAYS, 14);
    }
}
