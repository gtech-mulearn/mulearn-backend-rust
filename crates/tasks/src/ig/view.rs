//! IG-lead tasks as `IGTaskSerializer` writes them, and
//! `GET dashboard/ig/tasks/{id}/`.

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::Value;
use sqlx::MySqlConnection;

use super::{NOT_FOUND, authorized};
use crate::TasksState;
use crate::access::TaskRoles;
use crate::skills::{self, Linked};

/// The joins of a task row.
pub const FROM: &str = "FROM task_list t
    LEFT JOIN channel c ON c.id = t.channel_id
    JOIN task_type ty ON ty.id = t.type_id
    LEFT JOIN level l ON l.id = t.level_id
    LEFT JOIN organization o ON o.id = t.org_id
    LEFT JOIN interest_group g ON g.id = t.ig_id
    LEFT JOIN user rv ON rv.id = t.reviewed_by_admin_id
    LEFT JOIN user ru ON ru.id = t.requested_by
    LEFT JOIN user cu ON cu.id = t.created_by
    LEFT JOIN user uu ON uu.id = t.updated_by";

/// The columns of a [`Row`].
pub const SELECT: &str = "SELECT t.id, t.hashtag, t.discord_link, t.title, t.description, t.karma,
    c.name AS channel, ty.title AS type_title, t.active <> 0 AS active, t.variable_karma <> 0 AS variable_karma,
    t.usage_count, l.name AS level, o.title AS org, g.name AS ig, t.ig_id, t.event, t.bonus_karma, t.bonus_time,
    t.approval_status, t.rejection_reason, rv.full_name AS reviewed_by, t.reviewed_at,
    ru.full_name AS requested_by, t.requested_at, cu.full_name AS created_by, t.created_at,
    uu.full_name AS updated_by, t.updated_at";

/// A task with its names.
#[derive(Debug, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct Row {
    pub id: String,
    pub hashtag: String,
    pub discord_link: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub karma: Option<i32>,
    pub channel: Option<String>,
    pub type_title: String,
    pub active: bool,
    pub variable_karma: bool,
    pub usage_count: Option<i32>,
    pub level: Option<String>,
    pub org: Option<String>,
    pub ig: Option<String>,
    pub ig_id: Option<String>,
    pub event: Option<String>,
    pub bonus_karma: Option<i32>,
    pub bonus_time: Option<NaiveDateTime>,
    pub approval_status: String,
    pub rejection_reason: Option<String>,
    pub reviewed_by: Option<String>,
    pub reviewed_at: Option<NaiveDateTime>,
    pub requested_by: Option<String>,
    pub requested_at: Option<NaiveDateTime>,
    pub created_by: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_by: Option<String>,
    pub updated_at: NaiveDateTime,
}

/// A row as `IGTaskSerializer` writes it.
#[derive(Debug, Serialize)]
#[allow(missing_docs)]
pub struct Item<'a> {
    pub id: &'a str,
    pub hashtag: &'a str,
    pub discord_link: Option<&'a str>,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub karma: Option<i32>,
    pub channel: Option<&'a str>,
    pub r#type: &'a str,
    pub active: bool,
    pub variable_karma: bool,
    pub usage_count: Option<i32>,
    pub level: Option<&'a str>,
    pub org: Option<&'a str>,
    pub ig: Option<&'a str>,
    pub ig_id: Option<&'a str>,
    pub event: Option<&'a str>,
    pub bonus_karma: Option<i32>,
    pub bonus_time: Option<String>,
    pub approval_status: &'a str,
    pub rejection_reason: Option<&'a str>,
    pub reviewed_by: Option<&'a str>,
    pub reviewed_at: Option<String>,
    pub requested_by: Option<&'a str>,
    pub requested_at: Option<String>,
    pub skills: Vec<&'a Linked>,
    pub created_by: Option<&'a str>,
    pub created_at: String,
    pub updated_by: Option<&'a str>,
    pub updated_at: String,
}

/// `r` with its skills among `linked`.
pub fn item<'a>(r: &'a Row, linked: &'a [Linked]) -> Item<'a> {
    Item {
        id: &r.id,
        hashtag: &r.hashtag,
        discord_link: r.discord_link.as_deref(),
        title: &r.title,
        description: r.description.as_deref(),
        karma: r.karma,
        channel: r.channel.as_deref(),
        r#type: &r.type_title,
        active: r.active,
        variable_karma: r.variable_karma,
        usage_count: r.usage_count,
        level: r.level.as_deref(),
        org: r.org.as_deref(),
        ig: r.ig.as_deref(),
        ig_id: r.ig_id.as_deref(),
        event: r.event.as_deref(),
        bonus_karma: r.bonus_karma,
        bonus_time: r.bonus_time.map(drf_datetime),
        approval_status: &r.approval_status,
        rejection_reason: r.rejection_reason.as_deref(),
        reviewed_by: r.reviewed_by.as_deref(),
        reviewed_at: r.reviewed_at.map(drf_datetime),
        requested_by: r.requested_by.as_deref(),
        requested_at: r.requested_at.map(drf_datetime),
        skills: skills::of(linked, &r.id),
        created_by: r.created_by.as_deref(),
        created_at: drf_datetime(r.created_at),
        updated_by: r.updated_by.as_deref(),
        updated_at: drf_datetime(r.updated_at),
    }
}

/// Task `id` as `IGTaskSerializer` writes it.
pub async fn one(conn: &mut MySqlConnection, id: &str) -> ApiResult<Value> {
    let sql = format!("{SELECT} {FROM} WHERE t.id = ?");
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::NotFoundText(NOT_FOUND.into()))?;
    let linked = skills::of_tasks(&mut *conn, &[id]).await?;
    serde_json::to_value(item(&row, &linked)).map_err(ApiError::internal)
}

/// `GET dashboard/ig/tasks/{id}/`.
pub async fn get(State(st): State<TasksState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let roles = TaskRoles::load(&st.core.permissions, user.id()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let task = authorized(&mut conn, &roles, &id, "view", false).await?;
    Ok(envelope::ok(&one(&mut conn, &task.id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_keep_the_serializer_s_order_and_formats() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 8, 14).and_then(|d| d.and_hms_opt(10, 0, 0)).unwrap_or_default();
        let row = Row {
            id: "t1".into(),
            hashtag: "#h".into(),
            discord_link: None,
            title: "T".into(),
            description: None,
            karma: Some(5),
            channel: None,
            type_title: "Task".into(),
            active: false,
            variable_karma: false,
            usage_count: Some(1),
            level: None,
            org: None,
            ig: Some("Web".into()),
            ig_id: Some("g1".into()),
            event: None,
            bonus_karma: Some(0),
            bonus_time: None,
            approval_status: "pending".into(),
            rejection_reason: None,
            reviewed_by: None,
            reviewed_at: None,
            requested_by: Some("Asha".into()),
            requested_at: Some(t),
            created_by: Some("Asha".into()),
            created_at: t,
            updated_by: Some("Asha".into()),
            updated_at: t,
        };
        let linked = [Linked { task_id: "t1".into(), id: "s1".into(), name: "Rust".into(), code: "RS".into() }];
        let v = serde_json::to_value(item(&row, &linked)).unwrap_or_default();
        let keys: Vec<&str> = v.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
        assert_eq!(keys.len(), 29);
        assert_eq!((keys[7], keys[24], keys[28]), ("type", "skills", "updated_at"));
        assert_eq!(v["skills"], serde_json::json!([{"id": "s1", "name": "Rust", "code": "RS"}]));
        assert_eq!(v["requested_at"], drf_datetime(t));
    }
}
