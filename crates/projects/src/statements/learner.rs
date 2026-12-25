//! The learner reads of `learner_views.py`: the public feed and detail
//! (`ProblemStatementListAPI`, `ProblemStatementDetailAPI`), the caller's
//! own interaction and the counts. Only published statements a learner may
//! see are found (W4-PRJ-8).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::{AuthUser, MaybeUserStrict};
use platform::envelope::{self, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::search::like_exact;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::manage::{search_terms, source};
use super::rows::{self, FROM, Reader, Row};
use super::{LIVE, not_found};
use crate::ProjectsState;

/// `_published()`: what learners may see.
pub const VISIBLE: &str = "ps.status = 'Published'";

const SORTS: SortMap =
    SortMap(&[("published_at", &["ps.published_at"]), ("deadline", &["ps.deadline"]), ("title", &["ps.title"])]);

/// The feed's filter at `now`: published and live, then `source`,
/// `category`, `skill` (any listed skill, ignoring case), `company_id`,
/// `community_id`, `open_only=true` and the search, which here also reads
/// the description.
pub fn filter(raw: Option<&str>, now: NaiveDateTime) -> Where {
    let param = |k: &str| query_last(raw, k).filter(|v| !v.is_empty());
    let mut w = Where::default();
    w.and(VISIBLE, []).and(LIVE, []);
    if let Some(s) = source(raw) {
        w.and("ps.source = ?", [Arg::Str(s.to_owned())]);
    }
    if let Some(category) = param("category") {
        w.and("ps.category LIKE ?", [Arg::Str(like_exact(&category))]);
    }
    if let Some(skill) = param("skill") {
        // `= 1` as Django sends it: MySQL 8.4 turns a bare `EXISTS` over
        // this correlated JSON_TABLE into an uncorrelated semijoin that
        // matches no row.
        w.and(
            "(EXISTS (SELECT 1 FROM JSON_TABLE(ps.skills, '$[*]' COLUMNS (skill VARCHAR(50) PATH '$')) AS s
                      WHERE LOWER(s.skill) = LOWER(?))) = 1",
            [Arg::Str(platform::py::strip(&skill).to_owned())],
        );
    }
    if let Some(id) = param("company_id") {
        w.and("ps.company_id = ?", [Arg::Str(id)]);
    }
    if let Some(id) = param("community_id") {
        w.and("ps.community_id = ?", [Arg::Str(id)]);
    }
    if query_last(raw, "open_only").as_deref() == Some("true") {
        w.and("(ps.deadline IS NULL OR ps.deadline > ?)", [Arg::Time(now)]);
    }
    if let Some(text) = PageQuery::parse(raw).search {
        let (term, args) = search_terms(&["ps.title", "ps.description", "ps.category", "co.name", "org.title"], &text);
        w.and(term, args);
    }
    w
}

/// `GET dashboard/problem-statements/`: `{data: [S], pagination}`, newest
/// published first; public, a login adds the caller's `my_interaction`.
pub async fn list(
    State(st): State<ProjectsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let select = rows::select();
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SORTS,
        tiebreak: "ps.id",
        default_order: "ps.published_at DESC, ps.id ASC",
    };
    let w = filter(raw, chrono::Utc::now().naive_utc());
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let reader = Reader::Learner(user.as_ref().map(AuthUser::id));
    let data = rows::page(&st, &mut conn, &page.rows, reader).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `_published_or_none`: the statement if a learner may see it.
///
/// # Errors
/// 404 "Problem statement not found.", or a database error.
pub async fn published(conn: &mut MySqlConnection, id: &str) -> ApiResult<Row> {
    let filter = format!("{VISIBLE} AND {LIVE}");
    rows::fetch(conn, id, &filter, &[]).await?.ok_or_else(not_found)
}

/// `GET …/{id}/`: S; public, a login adds `my_interaction`.
pub async fn one(
    State(st): State<ProjectsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let row = published(&mut conn, &id).await?;
    let reader = Reader::Learner(user.as_ref().map(AuthUser::id));
    let mut shown = rows::page(&st, &mut conn, std::slice::from_ref(&row), reader).await?;
    Ok(envelope::ok(&shown.pop().unwrap_or_default()))
}

/// The caller's interaction row.
#[derive(Debug, sqlx::FromRow)]
pub struct Mine {
    /// `status`.
    pub status: String,
    /// `submission_url`.
    pub submission_url: Option<String>,
    /// `submitted_at`.
    pub submitted_at: Option<NaiveDateTime>,
    /// `created_at`.
    pub created_at: NaiveDateTime,
    /// `updated_at`.
    pub updated_at: NaiveDateTime,
}

/// `_interaction_payload`: every key null without a row.
pub fn payload(mine: Option<&Mine>) -> Value {
    let time = |t: Option<NaiveDateTime>| t.map_or(Value::Null, |t| Value::String(drf_datetime(t)));
    json!({
        "status": mine.map(|m| &m.status),
        "submission_url": mine.and_then(|m| m.submission_url.as_ref()),
        "submitted_at": time(mine.and_then(|m| m.submitted_at)),
        "created_at": time(mine.map(|m| m.created_at)),
        "updated_at": time(mine.map(|m| m.updated_at)),
    })
}

/// The caller's interaction with `id`.
///
/// # Errors
/// A database error.
pub async fn mine(conn: &mut MySqlConnection, id: &str, user: &str) -> sqlx::Result<Option<Mine>> {
    sqlx::query_as(
        "SELECT CAST(status AS CHAR) AS status, submission_url, submitted_at, created_at, updated_at
           FROM problem_statement_interaction WHERE problem_statement_id = ? AND user_id = ?",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(conn)
    .await
}

/// `GET …/{id}/interaction/`.
pub async fn interaction(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let row = published(&mut conn, &id).await?;
    let mine = mine(&mut conn, &row.id, user.id()).await?;
    Ok(envelope::ok(&payload(mine.as_ref())))
}

/// `GET …/{id}/interaction/counts/`: `{Trying, Submitted}`.
pub async fn counts(State(st): State<ProjectsState>, _user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let row = published(&mut conn, &id).await?;
    Ok(envelope::ok(&rows::counts_for(&mut conn, &row.id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn the_feed_shows_live_published_statements_and_reads_its_filters() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(0, 0, 0).unwrap();
        let w = filter(Some("skill=%20PYTHON%20&open_only=true&source=Mulearn&search=x"), now);
        let t = w.terms();
        assert_eq!(&t[..3], [VISIBLE, LIVE, "ps.source = ?"]);
        assert!(t[3].contains("JSON_TABLE") && t[3].contains("LOWER(?)"));
        assert_eq!(t[4], "(ps.deadline IS NULL OR ps.deadline > ?)");
        assert!(t[5].contains("ps.description LIKE ?"));
        assert_eq!(w.args()[1], Arg::Str("PYTHON".into()));
        assert_eq!(filter(Some("open_only=1"), now).terms().len(), 2, "only the text true opens the filter");
    }

    #[test]
    fn no_interaction_is_all_nulls() {
        assert_eq!(
            payload(None),
            json!({"status": null, "submission_url": null, "submitted_at": null, "created_at": null, "updated_at": null})
        );
    }
}
