//! `GET dashboard/task/`, `active/` and `inactive/`: the staff task lists.
//!
//! - Live tasks only (`is_deleted = 0`); `active/` and `inactive/` add the
//!   `active` flag.
//! - `task_source` keeps the tasks of one origin: `company`, `ig_mentor`,
//!   `campus_mentor`, `ig_lead` or `platform`; other values are ignored.
//! - Search, sort and paging are Django's (`TASK_SEARCH_FIELDS`,
//!   `TASK_SORT_FIELDS`). `task/` is newest first; the other two are in id
//!   order without `sortBy`.
//! - Each page reads its gainer counts and skills in one query each.

use std::collections::HashMap;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{IDS, Where, fetch_in};
use platform::time::drf_datetime;
use serde::Serialize;

use crate::TasksState;
use crate::row::{IG_LEAD_LOG, IG_LEAD_TASK};

const FROM: &str = "FROM task_list t
    LEFT JOIN channel c ON c.id = t.channel_id
    JOIN task_type ty ON ty.id = t.type_id
    LEFT JOIN level l ON l.id = t.level_id
    LEFT JOIN organization o ON o.id = t.org_id
    LEFT JOIN interest_group g ON g.id = t.ig_id
    LEFT JOIN user uu ON uu.id = t.updated_by
    LEFT JOIN user cu ON cu.id = t.created_by";

const SELECT: &str =
    "SELECT t.id, t.hashtag, t.title, t.description, t.karma, c.name AS channel, ty.title AS type_title,
    t.active <> 0 AS active, t.variable_karma <> 0 AS variable_karma, t.usage_count, l.name AS level, o.title AS org,
    g.name AS ig, t.event, t.event_id, t.updated_at, uu.full_name AS updated_by, cu.full_name AS created_by,
    t.created_at, t.bonus_time, t.bonus_karma";

/// `TASK_SEARCH_FIELDS`.
const SEARCHED: [&str; 17] = [
    "t.hashtag",
    "t.title",
    "t.description",
    "t.karma",
    "c.name",
    "ty.title",
    "t.active",
    "t.variable_karma",
    "t.usage_count",
    "l.name",
    "o.title",
    "g.name",
    "t.event",
    "t.updated_at",
    "uu.full_name",
    "cu.full_name",
    "t.created_at",
];

/// `TASK_SORT_FIELDS`.
const SORT: SortMap = SortMap(&[
    ("hashtag", &["t.hashtag"]),
    ("title", &["t.title"]),
    ("description", &["t.description"]),
    ("karma", &["t.karma"]),
    ("channels", &["c.name"]),
    ("type", &["ty.title"]),
    ("active", &["t.active"]),
    ("variable_karma", &["t.variable_karma"]),
    ("usage_count", &["t.usage_count"]),
    ("level", &["l.name"]),
    ("org", &["o.title"]),
    ("ig", &["g.name"]),
    ("event", &["t.event"]),
    ("updated_at", &["t.updated_at"]),
    ("updated_by", &["uu.full_name"]),
    ("created_by", &["cu.full_name"]),
    ("created_at", &["t.created_at"]),
]);

/// Approved mentors of one scope (`IG_MENTOR` or `CAMPUS_MENTOR`): one `?`.
const MENTORS: &str = "t.requested_by IN (SELECT a.user_id FROM mentor_scope_grant sg
    JOIN mentor_application a ON a.id = sg.application_id
    JOIN user_mentor um ON um.user_id = a.user_id
    WHERE sg.scope_type = ? AND sg.is_active = 1 AND a.status = 'APPROVED' AND um.is_active = 1)";

/// Which tasks a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// Every live task, newest first.
    All,
    /// Live and active.
    Active,
    /// Live and inactive.
    Inactive,
}

/// Adds the `task_source` filter.
fn source(w: &mut Where, task_source: Option<&str>) {
    let not_ig_lead = format!("NOT {IG_LEAD_LOG}");
    match task_source {
        Some("company") => {
            w.and("t.requested_by IS NOT NULL AND EXISTS (SELECT 1 FROM company co WHERE co.company_user_id = t.requested_by)", []);
            w.and(&not_ig_lead, []);
        }
        Some(scope @ ("ig_mentor" | "campus_mentor")) => {
            w.and(MENTORS, [platform::sql::Arg::Str(scope.to_uppercase())]);
            w.and(&not_ig_lead, []);
        }
        Some("ig_lead") => {
            w.and(IG_LEAD_TASK, []);
        }
        Some("platform") => {
            w.and("t.requested_by IS NULL", []);
        }
        _ => {}
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    hashtag: String,
    title: String,
    description: Option<String>,
    karma: Option<i32>,
    channel: Option<String>,
    type_title: String,
    active: bool,
    variable_karma: bool,
    usage_count: Option<i32>,
    level: Option<String>,
    org: Option<String>,
    ig: Option<String>,
    event: Option<String>,
    event_id: Option<String>,
    updated_at: NaiveDateTime,
    updated_by: Option<String>,
    created_by: Option<String>,
    created_at: NaiveDateTime,
    bonus_time: Option<NaiveDateTime>,
    bonus_karma: Option<i32>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Skill {
    #[serde(skip)]
    task_id: String,
    id: String,
    name: String,
    code: String,
}

/// A row as `TaskListSerializer` writes it.
#[derive(Serialize)]
struct Item<'a> {
    id: &'a str,
    hashtag: &'a str,
    title: &'a str,
    description: Option<&'a str>,
    karma: Option<i32>,
    total_karma_gainers: i64,
    channel: Option<&'a str>,
    r#type: &'a str,
    active: bool,
    variable_karma: bool,
    usage_count: Option<i32>,
    level: Option<&'a str>,
    org: Option<&'a str>,
    ig: Option<&'a str>,
    event: Option<&'a str>,
    event_id: Option<&'a str>,
    updated_at: String,
    updated_by: Option<&'a str>,
    created_by: Option<&'a str>,
    created_at: String,
    bonus_time: Option<String>,
    bonus_karma: Option<i32>,
    skills: Vec<&'a Skill>,
}

/// The page's gainer counts and skills, one query each.
async fn extras(st: &TasksState, ids: &[&str]) -> sqlx::Result<(HashMap<String, i64>, Vec<Skill>)> {
    let counts: Vec<(String, i64)> = fetch_in(
        &st.core.pool,
        &format!(
            "SELECT task_id, COUNT(*) FROM karma_activity_log WHERE appraiser_approved = 1 AND task_id IN ({IDS})
             GROUP BY task_id"
        ),
        &[],
        ids,
    )
    .await?;
    let skills: Vec<Skill> = fetch_in(
        &st.core.pool,
        &format!(
            "SELECT k.task_id, s.id, s.name, s.code FROM task_skill_link k JOIN skill s ON s.id = k.skill_id
             WHERE k.task_id IN ({IDS}) ORDER BY k.task_id, k.id"
        ),
        &[],
        ids,
    )
    .await?;
    Ok((counts.into_iter().collect(), skills))
}

async fn respond(st: &TasksState, user: &AuthUser, raw: Option<&str>, which: Which) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::TaskManage).await?;
    let mut w = Where::default();
    w.and("t.is_deleted = 0", []);
    match which {
        Which::All => {}
        Which::Active => {
            w.and("t.active = 1", []);
        }
        Which::Inactive => {
            w.and("t.active = 0", []);
        }
    }
    source(&mut w, query_last(raw, "task_source").as_deref());
    w.search(&SEARCHED, PageQuery::parse(raw).search.as_deref());
    let select = format!("{SELECT} {FROM}");
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SORT,
        tiebreak: "t.id",
        default_order: if which == Which::All { "t.created_at DESC, t.id ASC" } else { "t.id ASC" },
    };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    let (counts, skills) = extras(st, &ids).await?;
    let items: Vec<Item<'_>> = page
        .rows
        .iter()
        .map(|r| Item {
            id: &r.id,
            hashtag: &r.hashtag,
            title: &r.title,
            description: r.description.as_deref(),
            karma: r.karma,
            total_karma_gainers: counts.get(&r.id).copied().unwrap_or(0),
            channel: r.channel.as_deref(),
            r#type: &r.type_title,
            active: r.active,
            variable_karma: r.variable_karma,
            usage_count: r.usage_count,
            level: r.level.as_deref(),
            org: r.org.as_deref(),
            ig: r.ig.as_deref(),
            event: r.event.as_deref(),
            event_id: r.event_id.as_deref(),
            updated_at: drf_datetime(r.updated_at),
            updated_by: r.updated_by.as_deref(),
            created_by: r.created_by.as_deref(),
            created_at: drf_datetime(r.created_at),
            bonus_time: r.bonus_time.map(drf_datetime),
            bonus_karma: r.bonus_karma,
            skills: skills.iter().filter(|s| s.task_id == r.id).collect(),
        })
        .collect();
    Ok(paged::respond(&items, &page.pagination))
}

/// `GET dashboard/task/`.
pub async fn all(State(st): State<TasksState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    respond(&st, &user, raw.as_deref(), Which::All).await
}

/// `GET dashboard/task/active/`.
pub async fn active(State(st): State<TasksState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    respond(&st, &user, raw.as_deref(), Which::Active).await
}

/// `GET dashboard/task/inactive/`.
pub async fn inactive(State(st): State<TasksState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    respond(&st, &user, raw.as_deref(), Which::Inactive).await
}
