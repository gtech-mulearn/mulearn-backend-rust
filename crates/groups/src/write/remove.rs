//! Deleting a group: `DELETE ig/{pk}/`, Admins only, refused while anything
//! uses the group (owner ruling Q4).
//!
//! Django let the platform IG Lead delete too, and its delete cascaded
//! through members' task history, karma, levels, learning circles and
//! chapters (W2-IGA-44); it deleted three of the group's four roles before
//! its transaction and left the co-lead role and the campus catalog rows
//! (W2-IGA-8, -9), and answered success for an unknown id (W2-IGA-3). Here
//! the roles, the catalog rows, the image attachments and the row go in one
//! transaction, after the uses are counted under the row's lock (and
//! W2-IGA-64).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::in_use::{self, Use};
use platform::media::Picture;
use platform::media_attach;
use platform::permission::Permission;

use super::titles;
use crate::GroupsState;

/// What still uses a group. Partner links and media content links are the
/// group's own settings and go with it (their keys cascade).
pub const USES: [Use; 17] = [
    Use { label: "members", table: "user_ig_link", column: "ig_id" },
    Use { label: "tasks", table: "task_list", column: "ig_id" },
    Use { label: "learning circles", table: "learning_circle", column: "ig_id" },
    Use { label: "campus chapters", table: "campus_ig_chapter", column: "ig_id" },
    Use { label: "impact projects", table: "impact_project", column: "ig_id" },
    Use { label: "karma records", table: "user_ig_karma", column: "ig_id" },
    Use { label: "levels", table: "user_ig_lvl_link", column: "ig_id" },
    Use { label: "level history", table: "user_ig_lvl_log", column: "ig_id" },
    Use { label: "role links", table: "user_role_link", column: "ig_id" },
    Use { label: "direct grants", table: "user_grant", column: "ig_id" },
    Use { label: "opportunities", table: "ig_opportunity", column: "ig_id" },
    Use { label: "mentor sessions", table: "mentor_session", column: "ig_id" },
    Use { label: "mentor task requests", table: "mentor_task_request", column: "ig_id" },
    // These would only lose the group (SET NULL): an event or a mentor's
    // slot for this group would quietly become one for no group.
    Use { label: "events", table: "events", column: "ig_id" },
    Use { label: "organised events", table: "events", column: "organiser_ig_id" },
    Use { label: "scoped events", table: "events", column: "scope_ig_id" },
    Use { label: "mentor slots", table: "mentor_availability_slot", column: "ig_id" },
];

/// `DELETE ig/{pk}/`.
pub async fn remove(State(st): State<GroupsState>, user: AuthUser, Path(pk): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::IgDelete).await?;
    let mut tx = st.core.pool.begin().await?;
    let row: Option<(String, String, String)> =
        sqlx::query_as("SELECT id, name, code FROM interest_group WHERE id = ? FOR UPDATE")
            .bind(&pk)
            .fetch_optional(&mut *tx)
            .await?;
    let (id, name, code) = row.ok_or_else(|| ApiError::bad("Interest Group not found"))?;
    let counts = in_use::count(&mut tx, &USES, &id).await?;
    if let Some(text) = in_use::refusal("Interest Group", &counts) {
        return Err(ApiError::bad(text));
    }
    let holders = titles::holders(&mut tx, &name, &code).await?;
    titles::remove(&mut tx, &name, &code).await?;
    media_attach::clear(&mut tx, "interest_group", &id, user.id()).await?;
    sqlx::query("DELETE FROM interest_group WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    tx.commit().await?;
    super::drop_legacy(&st, &id, &[Picture::IgCover, Picture::IgIcon]).await;
    st.core.permissions.invalidate_many(&holders).await;
    st.core.django_cache.bump_ig_list().await;
    st.core.webhooks.general_update("ig", "delete", &[&name, &code]);
    Ok(envelope::ok_message("ig deleted successfully"))
}
