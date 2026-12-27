//! The tasks of an event (`task_views.py`): its managers list, read,
//! create, edit and delete them (`dashboard/events/manage/{id}/tasks/…`),
//! and `dashboard/events/tasks/` lists the live tasks of the events the
//! caller may see ([`feed`]).
//!
//! A manager manages the event (`events::dash::access::manages`) or holds
//! `event.view_any` (reads) or `event.manage_any` (writes); others are told "You do not have
//! permission to manage tasks for this event.". The event must not be
//! cancelled or deleted.
//!
//! | Route | Methods | Module |
//! |---|---|---|
//! | `manage/{id}/tasks/` | GET, POST | [`list`], [`write::create`] |
//! | `manage/{id}/tasks/meta/` | GET | [`meta`] |
//! | `manage/{id}/tasks/{task_id}/` | GET, PATCH, DELETE | [`detail`], [`write`] |
//! | `tasks/` | GET | [`feed`] |
//!
//! A task is shown as `EventTaskSerializer` shows it. The list is Django's
//! page (search `title`, `hashtag`, `description`; sort `created_at`,
//! `karma`, `title`), in id order without `sortBy`. The meta lists are by
//! name or title, then id (W4-EVT-12).

pub mod feed;
pub mod form;
pub mod write;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use events::rows::EventRow;
use platform::Core;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::ig_media::{self, MinimalIg};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::TasksState;

/// The refusal of a caller who does not manage the event.
pub const NOT_MANAGER: &str = "You do not have permission to manage tasks for this event.";

/// The refusal of a task that is missing, deleted or another event's.
pub const NOT_FOUND: &str = "Task not found or does not belong to this event.";

/// The live event `id` when the caller manages it or holds `action`
/// (`event.view_any` for reads, `event.manage_any` for writes); locked when
/// `lock`.
///
/// # Errors
/// 400 "Event not found." or [`NOT_MANAGER`].
pub async fn managed(
    core: &Core,
    conn: &mut MySqlConnection,
    user: &AuthUser,
    (id, lock): (&str, bool),
    action: Permission,
) -> ApiResult<EventRow> {
    let (ev, _) = events::dash::manage::managed_as(core, conn, user, (id, true, lock), action, NOT_MANAGER).await?;
    Ok(ev)
}

const FROM: &str = "FROM task_list t
    JOIN task_type ty ON ty.id = t.type_id
    LEFT JOIN interest_group g ON g.id = t.ig_id
    LEFT JOIN level l ON l.id = t.level_id
    LEFT JOIN channel c ON c.id = t.channel_id
    LEFT JOIN organization o ON o.id = t.org_id";

const SELECT: &str = "SELECT t.id, t.hashtag, t.title, t.description, t.karma, t.approval_status,
    t.active <> 0 AS active, t.type_id, ty.title AS type_title, t.ig_id, g.name AS ig_name, t.level_id,
    l.name AS level_name, c.name AS channel, o.title AS org, t.variable_karma <> 0 AS variable_karma, t.usage_count,
    t.bonus_time, t.bonus_karma, t.created_by, t.created_at, t.updated_at";

/// One event task with what the serializer names.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct Row {
    pub id: String,
    pub hashtag: String,
    pub title: String,
    pub description: Option<String>,
    pub karma: Option<i32>,
    pub approval_status: String,
    pub active: bool,
    pub type_id: String,
    pub type_title: String,
    pub ig_id: Option<String>,
    pub ig_name: Option<String>,
    pub level_id: Option<String>,
    pub level_name: Option<String>,
    pub channel: Option<String>,
    pub org: Option<String>,
    pub variable_karma: bool,
    pub usage_count: Option<i32>,
    pub bonus_time: Option<NaiveDateTime>,
    pub bonus_karma: Option<i32>,
    pub created_by: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// The live task `task_id` of event `event_id`.
///
/// # Errors
/// A failed query.
pub async fn one(conn: &mut MySqlConnection, event_id: &str, task_id: &str) -> sqlx::Result<Option<Row>> {
    let sql = format!("{SELECT} {FROM} WHERE t.id = ? AND t.event_id = ? AND t.is_deleted = 0");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(task_id).bind(event_id).fetch_optional(conn).await
}

/// The rows as `EventTaskSerializer(many=True)` shows them: group images
/// and creators loaded at once.
///
/// # Errors
/// A failed query.
pub async fn show(core: &Core, rows: &[Row]) -> sqlx::Result<Vec<Value>> {
    let igs: Vec<&str> = rows.iter().filter(|r| r.ig_name.is_some()).filter_map(|r| r.ig_id.as_deref()).collect();
    let images = ig_media::load(&core.pool, &core.media, &igs).await?;
    let creators: Vec<&str> = rows.iter().map(|r| r.created_by.as_str()).collect();
    let users = events::dash::people::minimal(core, &creators).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let ig = r.ig_id.as_deref().zip(r.ig_name.as_deref()).map(|(id, name)| MinimalIg::new(id, name, &images));
            let level =
                r.level_id.as_deref().zip(r.level_name.as_deref()).map(|(id, name)| json!({ "id": id, "name": name }));
            json!({
                "id": r.id, "hashtag": r.hashtag, "title": r.title, "description": r.description, "karma": r.karma,
                "approval_status": r.approval_status, "active": r.active,
                "type": { "id": r.type_id, "title": r.type_title }, "ig": ig, "level": level,
                "channel": r.channel, "org": r.org, "variable_karma": r.variable_karma, "usage_count": r.usage_count,
                "bonus_time": r.bonus_time.map(drf_datetime), "bonus_karma": r.bonus_karma,
                "created_by": events::dash::people::of(&users, Some(&r.created_by)),
                "created_at": drf_datetime(r.created_at), "updated_at": drf_datetime(r.updated_at),
            })
        })
        .collect())
}

/// One task as the serializer shows it.
///
/// # Errors
/// A failed query.
pub async fn show_one(core: &Core, row: Row) -> sqlx::Result<Value> {
    Ok(show(core, std::slice::from_ref(&row)).await?.pop().unwrap_or(Value::Null))
}

const SORT: SortMap = SortMap(&[("created_at", &["t.created_at"]), ("karma", &["t.karma"]), ("title", &["t.title"])]);

/// `GET manage/{id}/tasks/`.
pub async fn list(
    State(st): State<TasksState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let ev = managed(core, &mut conn, &user, (&id, false), Permission::EventViewAny).await?;
    drop(conn);
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.and("t.event_id = ? AND t.is_deleted = 0", [Arg::Str(ev.id)]);
    w.search(&["t.title", "t.hashtag", "t.description"], PageQuery::parse(raw).search.as_deref());
    let select = format!("{SELECT} {FROM}");
    let list = List { count_from: FROM, select: &select, sort: SORT, tiebreak: "t.id", default_order: "t.id ASC" };
    let page = list.fetch::<Row>(&core.pool, raw, &w.sql(), w.args()).await?;
    Ok(paged::respond(&show(core, &page.rows).await?, &page.pagination))
}

/// `GET manage/{id}/tasks/{task_id}/`.
pub async fn detail(
    State(st): State<TasksState>,
    user: AuthUser,
    Path((id, task_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let ev = managed(core, &mut conn, &user, (&id, false), Permission::EventViewAny).await?;
    let row = one(&mut conn, &ev.id, &task_id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    drop(conn);
    Ok(envelope::ok_with(&Message::general("Task detail retrieved."), &show_one(core, row).await?))
}

/// `GET manage/{id}/tasks/meta/`: the form's reference lists.
pub async fn meta(State(st): State<TasksState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    managed(core, &mut conn, &user, (&id, false), Permission::EventViewAny).await?;
    drop(conn);
    let pool = &core.pool;
    let pairs = |sql: &'static str| sqlx::query_as::<_, (String, String)>(sql).fetch_all(pool);
    let (types, igs, levels, channels, orgs) = tokio::try_join!(
        pairs("SELECT id, title FROM task_type ORDER BY title, id"),
        pairs("SELECT id, name FROM interest_group ORDER BY name, id"),
        pairs("SELECT id, name FROM level ORDER BY name, id"),
        pairs("SELECT id, name FROM channel ORDER BY name, id"),
        pairs("SELECT id, title FROM organization ORDER BY title, id"),
    )?;
    let named = |rows: Vec<(String, String)>, key: &str| -> Vec<Value> {
        rows.into_iter()
            .map(|(id, v)| {
                let mut m = serde_json::Map::new();
                m.insert("id".into(), Value::String(id));
                m.insert(key.into(), Value::String(v));
                Value::Object(m)
            })
            .collect()
    };
    Ok(envelope::ok_with(
        &Message::general("Task metadata retrieved."),
        &json!({
            "task_types": named(types, "title"),
            "interest_groups": named(igs, "name"),
            "levels": named(levels, "name"),
            "channels": named(channels, "name"),
            "organizations": named(orgs, "title"),
        }),
    ))
}
