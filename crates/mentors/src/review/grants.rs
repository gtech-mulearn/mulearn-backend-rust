//! `GET {id}/grants/` and `DELETE {id}/grants/{grant_id}/` (Django
//! `MentorScopeGrantListAPI` and `MentorScopeGrantRevokeAPI`,
//! mentor_views.py:1406-1525).
//!
//! Admins and the managers of the application's verified company may read
//! and revoke; anyone else gets the refusal whether or not the application
//! exists (W4-MEN-31). A revoke goes through [`crate::revoke`]: the
//! application ends `GRANT_REVOKED`, under its row lock (W4-MEN-28).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::permission::Permission;
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::access::{self, Decided};
use crate::model::NO_APPLICATION;
use crate::{MentorsState, revoke, rows};

/// The list's refusal.
pub const NOT_ALLOWED_VIEW: &str = "You are not authorized to view this mentor's grants.";
/// The revoke's refusal.
pub const NOT_ALLOWED_REVOKE: &str = "You are not authorized to revoke this mentor's grants.";
/// What a route asks: the Admin action that opens every application, the
/// refusal for anyone else, and whether to lock the application row.
struct Ask {
    action: Permission,
    refusal: &'static str,
    lock: bool,
}

/// The list's ask.
const VIEW: Ask = Ask { action: Permission::MentorView, refusal: NOT_ALLOWED_VIEW, lock: false };
/// The revoke's ask.
const REVOKE: Ask = Ask { action: Permission::MentorRevoke, refusal: NOT_ALLOWED_REVOKE, lock: true };

/// No active grant of that id on the application.
pub const NO_GRANT: &str = "Active grant not found.";
/// The note a grant revoke leaves on the application.
pub const REVOKED_NOTE: &str = "A mentor grant was revoked, setting the application status to Grant Revoked.";
/// The application note when a grant reaches its `expires_at`: the expiry
/// job revokes the whole application, as [`revoke`] does (W4-MEN-25).
pub const EXPIRED_NOTE: &str = "A mentor grant expired, setting the application status to Grant Revoked.";

/// The application the caller may act on, or the refusal: not found for an
/// Admin, the ask's refusal for everyone else.
async fn allowed(
    st: &MentorsState,
    conn: &mut MySqlConnection,
    user: &AuthUser,
    id: &str,
    ask: &Ask,
) -> ApiResult<Decided> {
    let admin = st.core.permissions.everywhere(user, ask.action).await?;
    let sql = format!(
        "SELECT {} FROM mentor_application a WHERE a.id = ?{}",
        Decided::COLUMNS,
        if ask.lock { " FOR UPDATE" } else { "" }
    );
    let found: Option<Decided> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut *conn).await?;
    match found {
        None if admin => Err(ApiError::coded(404, NO_APPLICATION)),
        Some(app) if admin || access::manages_company(conn, user.id(), &app).await? => Ok(app),
        _ => Err(ApiError::coded(403, ask.refusal)),
    }
}

/// `GET {id}/grants/`: every grant of the application, newest first.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let app = allowed(&st, &mut conn, &user, &id, &VIEW).await?;
    let grants = rows::grants_of(&mut conn, &app.id).await?;
    Ok(ok(&grants.iter().map(rows::GrantRow::json).collect::<Vec<Value>>()))
}

/// `DELETE {id}/grants/{grant_id}/`: revokes the whole application.
pub async fn revoke(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path((id, grant_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let app = allowed(&st, &mut tx, &user, &id, &REVOKE).await?;
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM mentor_scope_grant WHERE id = ? AND application_id = ? AND is_active = 1)",
    )
    .bind(&grant_id)
    .bind(&app.id)
    .fetch_one(&mut *tx)
    .await?;
    if !active {
        return Err(ApiError::coded(404, NO_GRANT));
    }
    let changed = revoke::revoke(&mut tx, &app.id, user.id(), Some(REVOKED_NOTE)).await?;
    tx.commit().await?;
    changed.sync(&st.core).await;
    Ok(ok_message("Grant revoked successfully. The associated application has been rejected."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_route_asks_its_own_action_and_only_the_revoke_locks() {
        assert_eq!((VIEW.action, VIEW.refusal, VIEW.lock), (Permission::MentorView, NOT_ALLOWED_VIEW, false));
        let revoke = (REVOKE.action, REVOKE.refusal, REVOKE.lock);
        assert_eq!(revoke, (Permission::MentorRevoke, NOT_ALLOWED_REVOKE, true), "a revoke locks the row (W4-MEN-28)");
    }
}
