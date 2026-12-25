//! `PATCH` and `DELETE verification/{link_id}/`.
//!
//! No one changes their own role links (C1). Mentor, Company, Intern and Intern
//! Lead links are refused here: their own flows check what this page cannot
//! (scope grants, the company's state, a team and dates; W2-USR-10). A change
//! is written with an audit row (W2-USR-31) in one transaction that holds the
//! user row; afterwards the user's role cache is cleared and the Discord bot
//! told. The "Role request" mail goes only when a link becomes verified, and is
//! queued after the commit (W2-USR-8). Removing a link tells Discord too
//! (W2-USR-9) and moves an intern's team membership as Django does. The
//! links of a suspended or erased account are out of the queue and are
//! neither set nor removed here (ADR 0012, W2-USR-35).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::celery::Task;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors, boolean_field};
use platform::permission::Permission;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::rows::{Extras, Row};
use interns::membership::{ActorRole, By};
use platform::permission::role;

use crate::UsersState;

/// Unknown link id.
pub const NOT_FOUND: &str = "Role link not found.";
/// The caller's own link.
pub const OWN: &str = "You can't change your own roles. Ask another admin.";
/// A Mentor link.
pub const MENTOR_FLOW: &str = "Mentor roles are approved through mentor applications, not here.";
/// A Company link.
pub const COMPANY_FLOW: &str = "Company roles are approved through company verification, not here.";
/// An Intern or Intern Lead link.
pub const INTERN_FLOW: &str =
    "Intern and Intern Lead can't be verified here. Use roles/user-role/ with a team and dates.";
/// `DELETE` done.
pub const DELETED: &str = "Link deleted successfully";
/// The mail's subject.
pub const SUBJECT: &str = "Role request at μLearn!";

/// The flow that verifies a link of `title`, when it is not this page.
///
/// ```
/// use users::verification::write::{other_flow, MENTOR_FLOW};
/// assert_eq!(other_flow("Mentor"), Some(MENTOR_FLOW));
/// assert!(other_flow("Intern Lead").is_some() && other_flow("Company").is_some());
/// assert_eq!(other_flow("Enabler"), None);
/// ```
pub fn other_flow(title: &str) -> Option<&'static str> {
    match title {
        "Mentor" => Some(MENTOR_FLOW),
        "Company" => Some(COMPANY_FLOW),
        role::INTERN | role::INTERN_LEAD => Some(INTERN_FLOW),
        _ => None,
    }
}

/// The link's row, when it exists.
async fn find(pool: &MySqlPool, link: &str) -> sqlx::Result<Option<Row>> {
    sqlx::query_as(sqlx::AssertSqlSafe(super::rows::select("l.id = ?"))).bind(link).fetch_optional(pool).await
}

/// The link, refused when unknown or the caller's own.
async fn target(st: &UsersState, user: &AuthUser, link: &str) -> ApiResult<Row> {
    st.core.permissions.require(user, Permission::RoleVerify).await?;
    let row = find(&st.core.pool, link).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if row.user_id == user.id() {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    Ok(row)
}

/// The body's `verified`: `None` when not sent.
///
/// # Errors
/// DRF's `BooleanField` message, under `verified`.
pub fn wanted(body: &Body) -> Result<Option<bool>, Errors> {
    let Some(v) = body.get("verified") else { return Ok(None) };
    boolean_field(v, false).map_err(|e| {
        let mut errors = Errors::default();
        errors.add("verified", e);
        errors
    })
}

/// `PATCH verification/{link_id}/`.
pub async fn patch(
    State(st): State<UsersState>,
    user: AuthUser,
    Path(link_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let row = target(&st, &user, &link_id).await?;
    if let Some(flow) = other_flow(&row.role_title) {
        return Err(ApiError::bad(flow));
    }
    let body = Body::parse(&headers, &bytes)?;
    let wanted = wanted(&body).map_err(Errors::into_general_error)?;
    let changed = match wanted {
        Some(v) if v != row.verified => set(&st, &user, &row, v).await?,
        _ => false,
    };
    let row = find(&st.core.pool, &link_id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let extras = Extras::load(&st.core.pool, std::slice::from_ref(&row)).await?;
    let shown = extras.json(&row);
    if changed {
        after_change(&st, &row.user_id).await;
        if row.verified {
            mail(&st, &shown);
        }
    }
    Ok(envelope::ok(&json!({"user_role_link": shown})))
}

/// Sets the link's `verified` under the user's row lock; whether it changed
/// (the link may have changed or gone since it was read).
async fn set(st: &UsersState, user: &AuthUser, row: &Row, verified: bool) -> ApiResult<bool> {
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, &row.user_id).await?.is_active() {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let done = sqlx::query("UPDATE user_role_link SET verified = ? WHERE id = ? AND verified <> ?")
        .bind(verified)
        .bind(&row.id)
        .bind(verified)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if done == 0 {
        return Ok(false);
    }
    let entry = Entry {
        action: Action::RoleLinkVerify,
        actor_id: user.id(),
        subject_id: Some(&row.user_id),
        ig_id: None,
        entity_name: "user_role_link",
        entity_id: &row.id,
        old_data: Some(json!({"verified": !verified, "role": row.role_title})),
        new_data: Some(json!({"verified": verified, "role": row.role_title})),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    Ok(true)
}

/// After a committed change: the user's roles are read again, and the
/// Discord bot syncs their roles.
async fn after_change(st: &UsersState, user_id: &str) {
    st.core.permissions.invalidate(user_id).await;
    st.core.webhooks.general_update("user-role", "update", &[user_id]);
}

/// Queues the "Role request" mail for a link that became verified.
fn mail(st: &UsersState, shown: &Value) {
    let context = json!({"email": shown["email"], "full_name": shown["full_name"], "role_title": shown["role_title"]});
    let task =
        Task::new("mu_celery.task.send_email", vec![context, json!(SUBJECT), json!(["mentor_verification.html"])]);
    st.core.celery.hand_off(task.hidden(), "role_verified_mail");
}

/// `DELETE verification/{link_id}/`.
pub async fn delete(State(st): State<UsersState>, user: AuthUser, Path(link_id): Path<String>) -> ApiResult<Response> {
    let row = target(&st, &user, &link_id).await?;
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, &row.user_id).await?.is_active() {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let gone = sqlx::query("DELETE FROM user_role_link WHERE id = ?").bind(&row.id).execute(&mut *tx).await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let by = By { actor: user.id(), role: ActorRole::Admin, now: platform::time::now_micros() };
    let lost = interns::membership::on_roles_lost(&mut tx, &by, &row.user_id, &[row.role_title.as_str()]).await?;
    let entry = Entry {
        action: Action::RoleLinkDelete,
        actor_id: user.id(),
        subject_id: Some(&row.user_id),
        ig_id: None,
        entity_name: "user_role_link",
        entity_id: &row.id,
        old_data: Some(json!({"role": row.role_title, "verified": row.verified})),
        new_data: None,
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    after_change(&st, &row.user_id).await;
    lost.sync(&st.core).await;
    Ok(envelope::ok_message(DELETED))
}
