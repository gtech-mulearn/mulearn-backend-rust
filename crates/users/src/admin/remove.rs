//! `DELETE {user_id}/`: an Admin erases an account.
//!
//! Django hard-deleted the row, cascading into other people's data
//! (W2-USR-11). Here it is the soft delete of ADR 0012 ([`crate::erase`]),
//! with the acting Admin in a `USER_DELETE` audit row. No one erases their
//! own account here, and the system account is never erased.

use axum::extract::{Path, State};
use axum::response::Response;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::permission::Permission;
use platform::time::now_micros;

use crate::{UsersState, erase};

/// An unknown, suspended or already erased account.
pub const NOT_FOUND: &str = "User not found.";
/// The caller's own account.
pub const SELF: &str = "You can't delete your own account here.";
/// `SYSTEM_ADMIN_ID`.
pub const SYSTEM: &str = "The system account can't be deleted.";
/// The success message.
pub const DELETED: &str = "User deleted successfully";

/// `DELETE {user_id}/`.
pub async fn delete(State(st): State<UsersState>, user: AuthUser, Path(user_id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::UserManage).await?;
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, &user_id).await? {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let id: String =
        sqlx::query_scalar("SELECT id FROM `user` WHERE id = ?").bind(&user_id).fetch_one(&mut *tx).await?;
    if id == user.id() {
        return Err(ApiError::Forbidden(SELF.to_owned()));
    }
    if st.core.settings.system_admin_id.as_deref() == Some(id.as_str()) {
        return Err(ApiError::Forbidden(SYSTEM.to_owned()));
    }
    if !erase::erase(&mut tx, &id, now_micros()).await? {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let entry = Entry {
        action: Action::UserDelete,
        actor_id: user.id(),
        subject_id: Some(&id),
        ig_id: None,
        entity_name: "user",
        entity_id: &id,
        old_data: None,
        new_data: None,
        remarks: Some("erased (ADR 0012)".to_owned()),
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    st.core.permissions.invalidate(&id).await;
    erase::hide_pictures(&st.core.media, &id).await;
    Ok(envelope::ok_message(DELETED))
}
