//! `GET dashboard/task/{id}/` and the task as the staff form shows it
//! (`TaskModifySerializer`: relations as ids).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::permission::Permission;
use platform::time::drf_datetime;
use serde::Serialize;

use crate::TasksState;
use crate::row::{Scope, TaskRow, load};

/// Django's text for a task that is missing or deleted.
pub const NOT_FOUND: &str = "Task not found.";

/// The task in the staff form's shape.
#[derive(Serialize)]
pub struct Form<'a> {
    hashtag: &'a str,
    discord_link: Option<&'a str>,
    title: &'a str,
    description: Option<&'a str>,
    karma: Option<i32>,
    channel: Option<&'a str>,
    r#type: &'a str,
    active: bool,
    variable_karma: bool,
    usage_count: Option<i32>,
    level: Option<&'a str>,
    org: Option<&'a str>,
    ig: Option<&'a str>,
    event: Option<&'a str>,
    updated_by: &'a str,
    created_by: &'a str,
    bonus_karma: Option<i32>,
    bonus_time: Option<String>,
    event_id: Option<&'a str>,
}

impl<'a> From<&'a TaskRow> for Form<'a> {
    fn from(t: &'a TaskRow) -> Self {
        Self {
            hashtag: &t.hashtag,
            discord_link: t.discord_link.as_deref(),
            title: &t.title,
            description: t.description.as_deref(),
            karma: t.karma,
            channel: t.channel_id.as_deref(),
            r#type: &t.type_id,
            active: t.active,
            variable_karma: t.variable_karma,
            usage_count: t.usage_count,
            level: t.level_id.as_deref(),
            org: t.org_id.as_deref(),
            ig: t.ig_id.as_deref(),
            event: t.event.as_deref(),
            updated_by: &t.updated_by,
            created_by: &t.created_by,
            bonus_karma: t.bonus_karma,
            bonus_time: t.bonus_time.map(drf_datetime),
            event_id: t.event_id.as_deref(),
        }
    }
}

/// `GET dashboard/task/{id}/`.
pub async fn get(State(st): State<TasksState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskManage).await?;
    let mut conn = st.core.pool.acquire().await?;
    let task =
        load(&mut conn, &id, Scope::Live, false).await?.ok_or_else(|| ApiError::NotFoundText(NOT_FOUND.into()))?;
    Ok(envelope::ok(&Form::from(&task)))
}
