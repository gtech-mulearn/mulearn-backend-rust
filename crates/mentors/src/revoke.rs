//! The one way an approved application loses its grants (Q2, Q3; W4-MEN-4),
//! used by grant revoke, the Admin revoke, supersede on approval and the
//! roles routes.
//!
//! Django wrote `REJECTED` on some removal paths (the roles DELETE and
//! supersede) and `GRANT_REVOKED` on others, so a removed mentor could edit a
//! `REJECTED` application and resubmit it. Every removal now ends in
//! `GRANT_REVOKED`, which the applicant cannot edit and no one can approve
//! again (W4-MEN-2).
//!
//! [`revoke`] runs inside the caller's transaction and, for one application:
//!
//! 1. locks its row (W4-MEN-28) and does nothing when it is already
//!    revoked (callers pass approved applications, or one with an active
//!    grant);
//! 2. writes `GRANT_REVOKED`, who and when, and the note when there is one;
//! 3. deactivates every active grant of it;
//! 4. releases its interest groups (preferred ids and IG grants) that no
//!    other approved application still claims;
//! 5. deletes the Mentor role link when no approved application remains;
//! 6. moves a mentor persona that pointed at a lost scope back to learner
//!    (W4-MEN-26);
//! 7. writes a `MENTOR_REVOKE` audit row.
//!
//! The caller calls [`Changed::sync`] after the commit.

use platform::audit::{self, Action, Entry};
use platform::time::{now_micros, whole_second};
use serde_json::json;
use sqlx::MySqlConnection;

use crate::igs;
use crate::links::{self, Changed};
use crate::model::ENTITY;

/// The application row a revoke reads under its lock.
#[derive(sqlx::FromRow)]
struct Held {
    user_id: String,
    mentor_tier: String,
    org_id: Option<String>,
    status: String,
    preferred_ig_ids: Option<platform::json_text::JsonText>,
}

/// Revokes application `app_id`; see the module notes. Nothing changes,
/// and no user is reported, when it is missing or already revoked.
///
/// # Errors
/// A failed query.
pub async fn revoke(
    conn: &mut MySqlConnection,
    app_id: &str,
    actor: &str,
    note: Option<&str>,
) -> sqlx::Result<Changed> {
    let held: Option<Held> = sqlx::query_as(
        "SELECT user_id, mentor_tier, org_id, status, CAST(preferred_ig_ids AS CHAR) AS preferred_ig_ids FROM mentor_application WHERE id = ? FOR UPDATE",
    )
    .bind(app_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(app) = held.filter(|a| a.status != crate::model::GRANT_REVOKED) else { return Ok(Changed::default()) };
    // Django's `get_current_utc_time()`: whole seconds (no `auto_now` here).
    let now = whole_second(now_micros());
    sqlx::query(
        "UPDATE mentor_application SET status = 'GRANT_REVOKED', updated_by_id = ?, updated_at = ?, \
         verification_note = COALESCE(?, verification_note) WHERE id = ?",
    )
    .bind(actor)
    .bind(now)
    .bind(note)
    .bind(app_id)
    .execute(&mut *conn)
    .await?;
    let ig_grants: Vec<(String,)> = sqlx::query_as(
        "SELECT scope_id FROM mentor_scope_grant WHERE application_id = ? AND is_active = 1 \
         AND scope_type = 'IG_MENTOR' AND scope_id IS NOT NULL",
    )
    .bind(app_id)
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE mentor_scope_grant SET is_active = 0, revoked_by = ?, revoked_at = ? \
         WHERE application_id = ? AND is_active = 1",
    )
    .bind(actor)
    .bind(now)
    .bind(app_id)
    .execute(&mut *conn)
    .await?;
    let mut released = igs::stored(app.preferred_ig_ids.as_ref().map(|j| &j.0));
    released.extend(ig_grants.into_iter().map(|(id,)| id));
    igs::release(conn, &app.user_id, &released, app_id).await?;
    links::drop_mentor_role_if_unused(conn, &app.user_id).await?;
    links::settle_persona(conn, &app.user_id).await?;
    audit::record(
        conn,
        Entry {
            action: Action::MentorRevoke,
            actor_id: actor,
            subject_id: Some(&app.user_id),
            ig_id: None,
            entity_name: ENTITY,
            entity_id: app_id,
            old_data: Some(json!({"status": app.status})),
            new_data: Some(json!({
                "status": crate::model::GRANT_REVOKED,
                "mentor_tier": app.mentor_tier,
                "org_id": app.org_id,
                "verification_note": note,
            })),
            remarks: Some(format!("{} application {app_id} was revoked.", app.mentor_tier)),
        },
    )
    .await?;
    Ok(Changed::user(&app.user_id))
}

/// Revokes every application in `app_ids` (each as [`revoke`]), in id
/// order so that two revokes naming the same rows queue.
///
/// # Errors
/// A failed query.
pub async fn revoke_all(
    conn: &mut MySqlConnection,
    app_ids: &[String],
    actor: &str,
    note: Option<&str>,
) -> sqlx::Result<Changed> {
    let mut ids = app_ids.to_vec();
    ids.sort();
    ids.dedup();
    let mut changed = Changed::default();
    for id in &ids {
        changed.merge(revoke(conn, id, actor, note).await?);
    }
    Ok(changed)
}
