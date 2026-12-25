//! `reviews/monthly/` and `reviews/monthly/{id}/review/`
//! (`InternMonthlyReviewListAPI`, `InternMonthlyReviewReviewAPI`,
//! `ManageInternMonthlyReviewSerializer`). An approval writes the
//! 0-karma `#intern-monthly-review` Quest Log row.

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use notify::dispatch::Outbox;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::Body;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use serde_json::Value;
use sqlx::MySqlPool;

use super::{filters, owners, with_owner};
use crate::InternsState;
use crate::karma::{self, Activity};
use crate::manage::Scope;
use crate::manage::leave::review_form;
use crate::model::{APPROVED, PENDING, REJECTED, self_review_error};
use crate::reviews::{Row, SELECT, render};

/// `InternHashtag.MONTHLY_REVIEW_HASHTAG`.
pub const HASHTAG: &str = "#intern-monthly-review";
/// `InternKarmaSource.MONTHLY_REVIEW`.
pub const SOURCE: &str = "MONTHLY_REVIEW";
/// `InternHashtag.MONTHLY_REVIEW_KARMA`.
pub const KARMA: i64 = 0;

const FROM: &str =
    "FROM intern_monthly_review r JOIN `user` u ON u.id = r.user_id LEFT JOIN intern_teams tm ON tm.id = r.team_id";

async fn json(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<&str> = rows.iter().map(|r| r.user_id.as_str()).collect();
    let (rendered, owners) = tokio::try_join!(render(pool, rows), owners(pool, &ids))?;
    Ok(rendered.into_iter().zip(rows).map(|(v, r)| with_owner(v, &r.user_id, &owners)).collect())
}

/// `?year=` (2000–2100) and `?month=` (1–12) as Django checks them.
///
/// ```
/// use interns::manage::reviews::monthly::bounded;
/// assert_eq!(bounded("year", " 2026 "), Ok(2026));
/// assert_eq!(bounded("month", "13").unwrap_err(), "Invalid month. Use a number from 1 to 12.");
/// assert_eq!(bounded("year", "x").unwrap_err(), "Invalid year. Use a number from 2000 to 2100.");
/// ```
///
/// # Errors
/// Django's message.
pub fn bounded(param: &str, value: &str) -> Result<i64, String> {
    let (low, high) = if param == "year" { (2000, 2100) } else { (1, 12) };
    platform::py::int(value)
        .filter(|n| (low..=high).contains(n))
        .and_then(|n| i64::try_from(n).ok())
        .ok_or_else(|| format!("Invalid {param}. Use a number from {low} to {high}."))
}

/// `GET reviews/monthly/`: newest month first.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let raw = raw.as_deref();
    let mut w = filters(&scope, raw, "r");
    if let Some(status) = query_last(raw, "status").filter(|s| !s.is_empty()) {
        w.and("r.status = ?", [Arg::Str(status)]);
    }
    for param in ["year", "month"] {
        let Some(value) = query_last(raw, param).filter(|v| !v.is_empty()) else { continue };
        let n = bounded(param, &value).map_err(ApiError::bad)?;
        w.and(format!("r.{param} = ?"), [Arg::Int(n)]);
    }
    w.search(&["u.full_name", "u.muid", "tm.name"], PageQuery::parse(raw).search.as_deref());
    let select = SELECT.replacen("FROM intern_monthly_review r", FROM, 1);
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SortMap(&[
            ("created_at", &["r.created_at"]),
            ("year", &["r.year"]),
            ("month", &["r.month"]),
            ("status", &["r.status"]),
        ]),
        tiebreak: "r.id",
        default_order: "r.year DESC, r.month DESC, r.created_at DESC, r.id",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data = json(&st.core.pool, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

async fn find(pool: &MySqlPool, scope: &Scope, id: &str) -> sqlx::Result<Option<Row>> {
    let mut w = Where::default();
    w.and("r.id = ?", [Arg::Str(id.to_owned())]);
    scope.filter(&mut w, "r.team_id");
    let sql = format!("{SELECT} WHERE {} LIMIT 1", w.sql());
    platform::bind_args!(sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(pool).await
}

async fn one_json(pool: &MySqlPool, row: Row) -> sqlx::Result<Value> {
    Ok(json(pool, std::slice::from_ref(&row)).await?.pop().unwrap_or(Value::Null))
}

/// `GET reviews/monthly/{id}/review/`.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let row = find(&st.core.pool, &scope, &id).await?.ok_or_else(|| ApiError::bad("Monthly review not found."))?;
    Ok(ok(&one_json(&st.core.pool, row).await?))
}

/// `PATCH reviews/monthly/{id}/review/`: approve or reject a pending review.
pub async fn review(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let (action, note) = review_form(body.get("action"), body.get("review_note")).map_err(ApiError::bad)?;
    let mut tx = st.core.pool.begin().await?;
    let mut w = Where::default();
    w.and("r.id = ? AND r.status = ?", [Arg::Str(id), Arg::Str(PENDING.to_owned())]);
    scope.filter(&mut w, "r.team_id");
    let sql = format!("SELECT r.id, r.user_id, r.team_id FROM intern_monthly_review r WHERE {} FOR UPDATE", w.sql());
    let found: Option<(String, String, Option<String>)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(&mut *tx).await?;
    let Some((id, owner, team)) = found else { return Err(ApiError::bad("Pending monthly review not found.")) };
    if let Some(text) = self_review_error(&owner, &scope.actor, "monthly review") {
        return Err(ApiError::bad(text));
    }
    let now = st.now();
    let status = if action == "approve" { APPROVED } else { REJECTED };
    sqlx::query(
        "UPDATE intern_monthly_review SET status = ?, reviewed_by = ?, reviewed_at = ?, review_note = ?, updated_by = ?, \
         updated_at = ? WHERE id = ?",
    )
    .bind(status)
    .bind(&scope.actor)
    .bind(now)
    .bind(&note)
    .bind(&scope.actor)
    .bind(now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    if status == APPROVED {
        let activity = Activity {
            user_id: &owner,
            karma: KARMA,
            source: SOURCE,
            hashtag: HASHTAG,
            actor: &scope.actor,
            team_id: team.as_deref(),
            task_id: None,
            at: now,
        };
        karma::award(&mut tx, &mut out, activity, "Monthly review approved").await?;
    }
    out.commit(tx).await?;
    let row = find(&st.core.pool, &Scope { admin: true, ..scope }, &id)
        .await?
        .ok_or_else(|| ApiError::bad("Monthly review not found."))?;
    let text = format!("Monthly review {} successfully.", status.to_lowercase());
    Ok(ok_with(&Message::general(&text), &one_json(&st.core.pool, row).await?))
}
