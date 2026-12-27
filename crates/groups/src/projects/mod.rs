//! Impact projects of interest groups.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `dashboard/ig/impact-projects/public/` | GET | anyone: projects of active groups | [`read`] |
//! | `dashboard/ig/{ig_id}/impact-projects/` | GET | login: groups the caller sees | [`read`] |
//! | `dashboard/ig/{ig_id}/impact-projects/` | POST | the group's managers | [`write`] |
//! | `dashboard/ig/{ig_id}/impact-projects/{project_id}/` | PATCH, DELETE | the group's managers | [`write`] |
//! | `dashboard/ig/{ig_id}/impact-projects/{project_id}/image/` | POST | the group's managers | [`image`] |
//!
//! Managers are Admins, the platform IG Lead and the group's
//! `"{code} IGLead"` (Django `_can_manage_ig`). Django refused the others
//! with 400; here with 403 (W2-IGA-4). Projects of a group that is not
//! active are listed only to those who see the group (W2-IGA-58; Django
//! listed them to everyone, publicly too).

pub mod form;
pub mod image;
pub mod read;
pub mod write;

use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use serde_json::Value;
use sqlx::{MySqlConnection, MySqlPool};

use crate::GroupsState;
use crate::access::IgRoles;
use crate::card::projects::{ProjectRow, SELECT, render};

/// Django's text for an unknown group.
pub const NO_GROUP: &str = "Interest Group Does Not Exist";
/// Django's text for an unknown project, or one of another group.
pub const NO_PROJECT: &str = "Impact Project Does Not Exist";
/// Django's text when the caller does not manage the group.
pub const NO_MANAGE: &str = "You do not have permission to manage this Interest Group";

/// The group a project route names.
#[derive(Debug, sqlx::FromRow)]
pub struct Group {
    /// Id.
    pub id: String,
    /// Name.
    pub name: String,
    /// Code.
    pub code: String,
}

/// Group `ig_id` when the caller manages it.
///
/// # Errors
/// 400 [`NO_GROUP`] for an unknown group, 403 [`NO_MANAGE`] when the caller
/// does not manage it, or a failed query.
pub async fn managed(st: &GroupsState, user: &AuthUser, ig_id: &str) -> ApiResult<Group> {
    let group: Group = sqlx::query_as("SELECT id, name, code FROM interest_group WHERE id = ?")
        .bind(ig_id)
        .fetch_optional(&st.core.pool)
        .await?
        .ok_or_else(|| ApiError::bad(NO_GROUP))?;
    let roles = IgRoles::load(&st.core.permissions, user).await?;
    if !roles.manages(&group.id) {
        return Err(ApiError::Forbidden(NO_MANAGE.to_owned()));
    }
    Ok(group)
}

/// Fails unless project `id` belongs to group `ig`; `lock` holds its row
/// for the caller's transaction.
///
/// # Errors
/// 400 [`NO_PROJECT`], or a failed query.
pub async fn project_of(conn: &mut MySqlConnection, ig: &str, id: &str, lock: bool) -> ApiResult<()> {
    let sql = if lock {
        "SELECT id FROM impact_project WHERE id = ? AND ig_id = ? FOR UPDATE"
    } else {
        "SELECT id FROM impact_project WHERE id = ? AND ig_id = ?"
    };
    let found: Option<String> = sqlx::query_scalar(sql).bind(id).bind(ig).fetch_optional(conn).await?;
    found.map(|_| ()).ok_or_else(|| ApiError::bad(NO_PROJECT))
}

/// Project `id` as the routes answer it (Django's `ImpactProjectSerializer`).
///
/// # Errors
/// 400 [`NO_PROJECT`] when it is gone, or a failed query.
pub async fn shown(st: &GroupsState, id: &str) -> ApiResult<Value> {
    let pool: &MySqlPool = &st.core.pool;
    let rows: Vec<ProjectRow> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE p.id = ?"))).bind(id).fetch_all(pool).await?;
    render(pool, &st.core.media, &rows).await?.pop().ok_or_else(|| ApiError::bad(NO_PROJECT))
}
