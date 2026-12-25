//! Tasks a company submits for admin approval (Django task_views.py):
//! `GET`/`POST tasks/` (`CompanyTaskListCreateAPI`) and `GET`, `PUT`,
//! `PATCH`, `DELETE tasks/{task_id}/` (`CompanyTaskDetailAPI`).
//!
//! Who may do what (owner ruling Q1, W4-COM-24):
//!
//! | Action | Owner, co-admin | Active mentor | Inactive mentor |
//! |---|---|---|---|
//! | list, detail | every task of the company | the same | nothing |
//! | create | a task waiting for approval (at most 5 waiting or returned) | a draft (at most 5 drafts) | nothing |
//! | edit | any task; it goes back to waiting, a draft is submitted | their own draft, which stays a draft | nothing |
//! | delete | yes | no | nothing |
//!
//! Drafts are inactive, never reach the review queue and count in no
//! analytics. The caps are counted under the company row lock
//! (W4-COM-13). The list is paginated and sorted, newest first by default
//! (W4-COM-22).

pub mod form;
pub mod write;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;
use tasks::skills::{self, Linked};

use crate::CompaniesState;
use crate::staff::{NO_PROFILE, acting};

/// The refusal of a list to a caller with no company.
pub const NO_LIST: &str = "You must have a verified company profile to view tasks.";
/// A task of another company, deleted or unknown.
pub const NOT_FOUND: &str = "Task not found.";

/// The joins of a task row (a literal, for `concat!`).
macro_rules! from {
    () => {
        "FROM task_list t
    LEFT JOIN channel c ON c.id = t.channel_id
    JOIN task_type ty ON ty.id = t.type_id
    LEFT JOIN level l ON l.id = t.level_id
    LEFT JOIN organization o ON o.id = t.org_id
    LEFT JOIN interest_group g ON g.id = t.ig_id
    LEFT JOIN user ru ON ru.id = t.requested_by"
    };
}

/// The columns of a task row (a literal, for `concat!`).
macro_rules! columns {
    () => {
        "SELECT t.id, t.hashtag, t.discord_link, t.title, t.description, t.karma,
    c.name AS channel, ty.title AS type_title, t.active <> 0 AS active, t.variable_karma <> 0 AS variable_karma,
    t.usage_count, l.name AS level, o.title AS org, g.name AS ig, t.event, t.bonus_karma, t.bonus_time,
    t.approval_status, t.rejection_reason, t.reviewed_at, ru.full_name AS requested_by_name, t.requested_at,
    t.created_at, t.updated_at"
    };
}

/// The joins of a task row.
pub const FROM: &str = from!();

/// The columns of a [`Row`].
pub const SELECT: &str = columns!();

/// The task list query: the rows, their sort keys and default order
/// (shared with the mentors' task proposals).
pub const LIST: List<'static> = List {
    count_from: FROM,
    select: concat!(columns!(), " ", from!()),
    sort: SortMap(&[
        ("hashtag", &["t.hashtag"]),
        ("title", &["t.title"]),
        ("karma", &["t.karma"]),
        ("ig", &["g.name"]),
        ("type", &["ty.title"]),
        ("approval_status", &["t.approval_status"]),
        ("created_at", &["t.created_at"]),
        ("updated_at", &["t.updated_at"]),
    ]),
    tiebreak: "t.id",
    default_order: "t.created_at DESC, t.id ASC",
};

/// A company task with its names (`CompanyTaskListSerializer`).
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
    pub event: Option<String>,
    pub bonus_karma: Option<i32>,
    pub bonus_time: Option<NaiveDateTime>,
    pub approval_status: String,
    pub rejection_reason: Option<String>,
    pub reviewed_at: Option<NaiveDateTime>,
    pub requested_by_name: Option<String>,
    pub requested_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Row {
    /// The row in the serializer's field order, with its skills among
    /// `linked` by skill id.
    pub fn json(&self, linked: &[Linked]) -> Value {
        let mut mine = skills::of(linked, &self.id);
        mine.sort_by(|a, b| a.id.cmp(&b.id));
        json!({
            "id": self.id, "hashtag": self.hashtag, "discord_link": self.discord_link, "title": self.title,
            "description": self.description, "karma": self.karma, "channel": self.channel, "type": self.type_title,
            "active": self.active, "variable_karma": self.variable_karma, "usage_count": self.usage_count,
            "level": self.level, "org": self.org, "ig": self.ig, "event": self.event,
            "bonus_karma": self.bonus_karma, "bonus_time": self.bonus_time.map(drf_datetime),
            "approval_status": self.approval_status, "rejection_reason": self.rejection_reason,
            "reviewed_at": self.reviewed_at.map(drf_datetime), "requested_by_name": self.requested_by_name,
            "requested_at": self.requested_at.map(drf_datetime), "skills": mine,
            "created_at": drf_datetime(self.created_at), "updated_at": drf_datetime(self.updated_at),
        })
    }
}

/// The list's `WHERE` for `company` and `raw`.
pub fn filter(company: &str, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("t.submitted_by_company_id = ? AND t.is_deleted = 0", [Arg::Str(company.to_owned())]);
    if let Some(status) = query_last(raw, "approval_status").filter(|s| !s.is_empty()) {
        w.and("t.approval_status = ?", [Arg::Str(status)]);
    }
    let cols = ["t.hashtag", "t.title", "t.description", "t.karma", "g.name", "ty.title", "t.approval_status"];
    w.search(&cols, PageQuery::parse(raw).search.as_deref());
    w
}

/// Task `id` of `company` as the list writes it, or 404.
///
/// # Errors
/// 404 [`NOT_FOUND`], or a failed query.
pub async fn one(conn: &mut MySqlConnection, company: &str, id: &str) -> ApiResult<Value> {
    let sql = format!("{SELECT} {FROM} WHERE t.id = ? AND t.submitted_by_company_id = ? AND t.is_deleted = 0");
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .bind(company)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    let linked = skills::of_tasks(&mut *conn, &[id]).await?;
    Ok(row.json(&linked))
}

/// `GET tasks/`.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let a = acting(&st.core.pool, user.id(), raw, ApiError::coded(403, NO_LIST)).await?;
    let w = filter(&a.company.id, raw);
    let page = LIST.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    let linked = skills::of_tasks(&st.core.pool, &ids).await?;
    let data: Vec<Value> = page.rows.iter().map(|r| r.json(&linked)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET tasks/{task_id}/`.
pub async fn detail(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let a = acting(&st.core.pool, user.id(), raw.as_deref(), ApiError::coded(403, NO_PROFILE)).await?;
    let mut conn = st.core.pool.acquire().await?;
    Ok(ok(&one(&mut conn, &a.company.id, &id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_reads_its_rows_from_the_joins() {
        assert!(LIST.select.starts_with(SELECT));
        assert!(LIST.select.ends_with(FROM));
        assert_eq!(FROM.matches("JOIN").count(), 6);
    }

    #[test]
    fn the_list_keeps_to_the_company_and_its_filters() {
        let w = filter("c1", Some("approval_status=draft&search=x"));
        assert!(w.sql().starts_with("t.submitted_by_company_id = ? AND t.is_deleted = 0"));
        assert!(w.sql().contains("t.approval_status = ?"));
        assert_eq!(w.sql().matches('?').count(), w.args().len());
        assert_eq!(filter("c1", Some("approval_status=")).args().len(), 1);
    }

    #[test]
    fn skills_are_written_by_skill_id() {
        let at = NaiveDateTime::default();
        let row = Row {
            id: "t1".into(),
            hashtag: "#h".into(),
            discord_link: None,
            title: "T".into(),
            description: None,
            karma: Some(5),
            channel: None,
            type_title: "Type".into(),
            active: false,
            variable_karma: false,
            usage_count: Some(1),
            level: None,
            org: None,
            ig: None,
            event: None,
            bonus_karma: Some(0),
            bonus_time: None,
            approval_status: "draft".into(),
            rejection_reason: None,
            reviewed_at: None,
            requested_by_name: Some("N".into()),
            requested_at: Some(at),
            created_at: at,
            updated_at: at,
        };
        let skill =
            |task: &str, id: &str| Linked { task_id: task.into(), id: id.into(), name: id.into(), code: id.into() };
        let linked = [skill("t1", "b"), skill("t2", "c"), skill("t1", "a")];
        let v = row.json(&linked);
        assert_eq!(v["skills"], json!([{"id": "a", "name": "a", "code": "a"}, {"id": "b", "name": "b", "code": "b"}]));
        assert_eq!(v["type"], "Type");
        let keys: Vec<&str> = v.as_object().map(|m| m.keys().map(String::as_str).collect()).unwrap_or_default();
        assert_eq!(keys.len(), 25);
        assert_eq!(keys.first(), Some(&"id"));
    }
}
