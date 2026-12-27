//! A group's status: one state machine (owner ruling Q5).
//!
//! - `requested` moves to `active`, `rejected` or `cancelled` through the
//!   request routes ([`crate::requests`]).
//! - `active` and `inactive` swap through `activate/` and `deactivate/`
//!   (Admins and the platform IG Lead).
//!
//! Django moved any status to any other: `activate/` approved requests and
//! revived rejected or cancelled groups, `deactivate/` shelved requests, and
//! an Admin's cancel ended active groups (W2-IGA-11). Approving skipped the
//! roles a created group gets (W2-IGA-10); here every move to `active`
//! creates the missing ones, and the first that creates them sends Discord
//! the group's "create". Every change moves the IG list version on
//! (W2-IGA-12).

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::permission::Permission;
use platform::time::now_micros;
use sqlx::MySqlConnection;

use crate::{GroupsState, roles};

/// The fields a status change reads, from the locked row.
#[derive(Debug, sqlx::FromRow)]
pub struct Locked {
    /// Id.
    pub id: String,
    /// Name.
    pub name: String,
    /// Code.
    pub code: String,
    /// Status before the change.
    pub status: String,
    /// The requester.
    pub created_by: String,
}

/// The group `pk`, its row locked until the transaction ends.
///
/// # Errors
/// A failed query.
pub async fn lock(conn: &mut MySqlConnection, pk: &str) -> sqlx::Result<Option<Locked>> {
    sqlx::query_as("SELECT id, name, code, status, created_by FROM interest_group WHERE id = ? FOR UPDATE")
        .bind(pk)
        .fetch_optional(conn)
        .await
}

/// Sets the status of `ig` as `actor`; moving to `active` creates the
/// group's missing roles. Returns whether roles were created, and the
/// `updated_at` written (MySQL keeps it to the second).
///
/// # Errors
/// A name that would take over another role ([`roles::ensure`]), or a
/// failed query.
pub async fn set_status(
    conn: &mut MySqlConnection,
    ig: &Locked,
    status: &str,
    actor: &str,
) -> Result<(bool, NaiveDateTime), ApiError> {
    let created = if status == "active" { roles::ensure(&mut *conn, &ig.name, &ig.code, actor).await? } else { false };
    let now = now_micros();
    sqlx::query("UPDATE interest_group SET status = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(status)
        .bind(actor)
        .bind(now)
        .bind(&ig.id)
        .execute(conn)
        .await?;
    Ok((created, now))
}

/// After the commit: the IG list version moves on, and a group whose roles
/// were created now is announced to Discord.
pub async fn announce(st: &GroupsState, ig: &Locked, created: bool) {
    st.core.django_cache.bump_ig_list().await;
    if created {
        st.core.webhooks.general_update("ig", "create", &[&ig.name, &ig.code]);
    }
}

/// Why `from` cannot become `to` through `activate/` or `deactivate/`, or
/// `None` when it can.
///
/// ```
/// use groups::lifecycle::switch_refusal;
/// assert_eq!(switch_refusal("inactive", "active"), None);
/// assert_eq!(switch_refusal("active", "inactive"), None);
/// assert_eq!(switch_refusal("active", "active").as_deref(), Some("Interest Group is already active"));
/// assert_eq!(
///     switch_refusal("requested", "active").as_deref(),
///     Some("Interest Group is 'requested': only an inactive Interest Group can be activated")
/// );
/// assert_eq!(
///     switch_refusal("rejected", "inactive").as_deref(),
///     Some("Interest Group is 'rejected': only an active Interest Group can be deactivated")
/// );
/// ```
pub fn switch_refusal(from: &str, to: &str) -> Option<String> {
    let (needed, verb) = if to == "active" { ("inactive", "activated") } else { ("active", "deactivated") };
    if from == to {
        Some(format!("Interest Group is already {to}"))
    } else if from != needed {
        Some(format!("Interest Group is '{from}': only an {needed} Interest Group can be {verb}"))
    } else {
        None
    }
}

/// Moves group `pk` between `active` and `inactive`.
async fn switch(st: &GroupsState, user: &AuthUser, pk: &str, to: &str) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::IgChangeStatus).await?;
    let mut tx = st.core.pool.begin().await?;
    let ig = lock(&mut tx, pk).await?.ok_or_else(|| ApiError::bad("Interest Group not found"))?;
    if let Some(refusal) = switch_refusal(&ig.status, to) {
        return Err(ApiError::bad(refusal));
    }
    let (created, _) = set_status(&mut tx, &ig, to, user.id()).await?;
    tx.commit().await?;
    announce(st, &ig, created).await;
    let verb = if to == "active" { "activated" } else { "deactivated" };
    Ok(envelope::ok_message(format!("{} {verb}", ig.name)))
}

/// `POST ig/{pk}/activate/`.
pub async fn activate(State(st): State<GroupsState>, user: AuthUser, Path(pk): Path<String>) -> ApiResult<Response> {
    switch(&st, &user, &pk, "active").await
}

/// `POST ig/{pk}/deactivate/`.
pub async fn deactivate(State(st): State<GroupsState>, user: AuthUser, Path(pk): Path<String>) -> ApiResult<Response> {
    switch(&st, &user, &pk, "inactive").await
}
