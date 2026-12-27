//! The task form's reference lists: `GET dashboard/task/channel/`, `ig/`,
//! `organization/`, `level/`, `task-types/` and `events/`.
//!
//! - The first five are login-only (owner decision Q10: Django allowed
//!   staff, Company, Mentor and IG or cluster leads; the data is public
//!   reference data, and the rule table never grants on a data role).
//! - `events/` keeps Django's Admin rule and constant list.
//! - Every list has a fixed order, name or title then id (W2-TSK-20: Django
//!   left four of them in plan order). Levels keep `level_order` first.

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::permission::Permission;
use serde::Serialize;

use crate::TasksState;

/// `Events.get_all_values()` (utils/types.py).
pub const LEGACY_EVENTS: [&str; 2] = ["LearningFest", "Top100"];

#[derive(Serialize, sqlx::FromRow)]
struct Named {
    id: String,
    name: String,
}

#[derive(Serialize, sqlx::FromRow)]
struct Titled {
    id: String,
    title: String,
}

#[derive(Serialize, sqlx::FromRow)]
struct LevelRow {
    id: String,
    name: String,
    level_order: i32,
}

/// `GET dashboard/task/channel/`.
pub async fn channels(State(st): State<TasksState>, _user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<Named> =
        sqlx::query_as("SELECT id, name FROM channel ORDER BY name, id").fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&rows))
}

/// `GET dashboard/task/ig/`: every interest group, whatever its status.
pub async fn igs(State(st): State<TasksState>, _user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<Named> =
        sqlx::query_as("SELECT id, name FROM interest_group ORDER BY name, id").fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&rows))
}

/// `GET dashboard/task/organization/`.
pub async fn organizations(State(st): State<TasksState>, _user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<Titled> =
        sqlx::query_as("SELECT id, title FROM organization ORDER BY title, id").fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&rows))
}

/// `GET dashboard/task/level/`.
pub async fn levels(State(st): State<TasksState>, _user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<LevelRow> = sqlx::query_as("SELECT id, name, level_order FROM level ORDER BY level_order, id")
        .fetch_all(&st.core.pool)
        .await?;
    Ok(envelope::ok(&rows))
}

/// `GET dashboard/task/task-types/`.
pub async fn task_types(State(st): State<TasksState>, _user: AuthUser) -> ApiResult<Response> {
    let rows: Vec<Titled> =
        sqlx::query_as("SELECT id, title FROM task_type ORDER BY title, id").fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&rows))
}

/// `GET dashboard/task/events/`: Admins only.
pub async fn events(State(st): State<TasksState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskViewEvents).await?;
    Ok(envelope::ok(&LEGACY_EVENTS))
}
