//! `GET students/<muid>/activity/`: Django's `CampusStudentActivityAPI` with
//! `StudentActivityTimelineSerializer`, for staff of their own college.
//!
//! A μID no account has is 400 "Student not found"; an account that is not a member of the caller's
//! college ([`crate::scope::Scope::members`]: Django took any link to it, verified or not, W3-CMP-18) is
//! 400 "Student not found in this campus". The answer is a page of the student's karma logs, newest first
//! (then by id), searched by task title and IG name: `{id, task_name, ig_name, karma, status, created_at}`,
//! `ig_name` left out for a task without an IG, `status` `Approved`, `Rejected` or `Pending`.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Map, Value, json};
use sqlx::FromRow;

use super::staff_college;
use crate::CampusState;
use crate::scope::Scope;

/// Django's 400 for an unknown μID.
pub const NO_STUDENT: &str = "Student not found";
/// Django's 400 for a student of another college.
pub const NOT_HERE: &str = "Student not found in this campus";

/// The timeline: newest first; `sortBy` is not read, as in Django.
pub const TIMELINE: List<'static> = List {
    count_from: "FROM karma_activity_log k LEFT JOIN task_list t ON t.id = k.task_id \
                 LEFT JOIN interest_group ig ON ig.id = t.ig_id",
    select: "SELECT k.id, t.title AS task_name, ig.name AS ig_name, k.karma, k.appraiser_approved, k.created_at \
             FROM karma_activity_log k LEFT JOIN task_list t ON t.id = k.task_id \
             LEFT JOIN interest_group ig ON ig.id = t.ig_id",
    sort: SortMap(&[]),
    tiebreak: "k.id",
    default_order: "k.created_at DESC, k.id DESC",
};

/// One karma log.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Entry {
    /// `karma_activity_log.id`.
    pub id: String,
    /// The task's title.
    pub task_name: Option<String>,
    /// The task's IG, when it has one.
    pub ig_name: Option<String>,
    /// Karma.
    pub karma: i64,
    /// The appraiser's verdict, `None` while pending.
    pub appraiser_approved: Option<bool>,
    /// When it was logged.
    pub created_at: NaiveDateTime,
}

/// The `status` of an appraiser verdict.
///
/// ```
/// use campus::college::activity::status;
/// assert_eq!((status(Some(true)), status(Some(false)), status(None)), ("Approved", "Rejected", "Pending"));
/// ```
pub fn status(approved: Option<bool>) -> &'static str {
    match approved {
        Some(true) => "Approved",
        Some(false) => "Rejected",
        None => "Pending",
    }
}

impl Entry {
    /// The entry in Django's keys, `ig_name` left out without an IG.
    ///
    /// ```
    /// use campus::college::activity::Entry;
    /// let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(8, 0, 0).unwrap();
    /// let e = Entry { id: "k".into(), task_name: Some("Post".into()), ig_name: None, karma: 10, appraiser_approved: None, created_at: t };
    /// assert_eq!(serde_json::Value::Object(e.json()).to_string(), r#"{"id":"k","task_name":"Post","karma":10,"status":"Pending","created_at":"2026-12-01T08:00:00Z"}"#);
    /// let with_ig = Entry { ig_name: Some("Web".into()), ..e };
    /// assert_eq!(with_ig.json().keys().nth(2).map(String::as_str), Some("ig_name"));
    /// ```
    pub fn json(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("id".into(), json!(self.id));
        m.insert("task_name".into(), json!(self.task_name));
        if let Some(ig) = &self.ig_name {
            m.insert("ig_name".into(), json!(ig));
        }
        m.insert("karma".into(), json!(self.karma));
        m.insert("status".into(), json!(status(self.appraiser_approved)));
        m.insert("created_at".into(), json!(drf_datetime(self.created_at)));
        m
    }
}

/// The logs of `student`, searched by task title and IG name.
///
/// ```
/// use campus::college::activity::filter;
/// assert_eq!(filter("u", None).sql(), "k.user_id = ?");
/// assert_eq!(filter("u", Some("web")).sql(), "k.user_id = ? AND (t.title LIKE ? OR ig.name LIKE ?)");
/// ```
pub fn filter(student: &str, search: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("k.user_id = ?", [Arg::Str(student.to_owned())]).search(&["t.title", "ig.name"], search);
    w
}

/// The account of `muid` if it is a member of `college`: 400 [`NO_STUDENT`] or [`NOT_HERE`] otherwise.
///
/// # Errors
/// The refusals, or a failed query.
pub async fn student_of(st: &CampusState, college: &str, muid: &str) -> ApiResult<String> {
    let pool = &st.core.pool;
    let id: Option<String> = sqlx::query_scalar("SELECT id FROM `user` WHERE muid = ? ORDER BY id LIMIT 1")
        .bind(muid)
        .fetch_optional(pool)
        .await?;
    let id = id.ok_or_else(|| ApiError::bad(NO_STUDENT))?;
    let members = Scope::College(college.to_owned()).members();
    let sql = format!("SELECT EXISTS (SELECT 1 FROM `user` u WHERE u.id = ? AND {})", members.sql());
    let q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&id);
    let member: bool = platform::bind_args!(q, members.args().iter().cloned()).fetch_one(pool).await?;
    if member { Ok(id) } else { Err(ApiError::bad(NOT_HERE)) }
}

/// `GET students/<muid>/activity/`.
pub async fn read(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(muid): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let college = staff_college(&st, &user).await?;
    let student = student_of(&st, &college, &muid).await?;
    let raw = raw.as_deref();
    let w = filter(&student, PageQuery::parse(raw).search.as_deref());
    let page = TIMELINE.fetch::<Entry>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(|e| Value::Object(e.json())).collect();
    Ok(paged::respond(&data, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timeline_is_newest_first_whatever_the_sort() {
        assert_eq!(TIMELINE.order(Some("sortBy=karma")), "k.created_at DESC, k.id DESC");
        assert_eq!(TIMELINE.order(None), "k.created_at DESC, k.id DESC");
        assert!(TIMELINE.select.ends_with(TIMELINE.count_from.trim_start_matches("FROM ")));
    }
}
