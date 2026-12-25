//! `reviews/timesheets/` and `reviews/timesheets/{id}/review/`
//! (`InternTimesheetListAPI`, `InternTimesheetReviewAPI`,
//! `ManageInternTimesheetSerializer`). A timesheet is never approved: a
//! Lead or Admin may only note it.

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::Body;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use serde_json::Value;
use sqlx::MySqlPool;

use super::{filters, note_form, owners, with_owner};
use crate::InternsState;
use crate::manage::Scope;
use crate::manage::missing::routes::iso_date;
use crate::model::self_review_error;
use crate::timesheets::{NOT_FOUND, Row, SELECT, render};

const FROM: &str = "FROM intern_daily_timesheet t JOIN `user` u ON u.id = t.user_id";

fn select() -> String {
    SELECT.replacen("FROM intern_daily_timesheet t", FROM, 1)
}

/// The rows as the manage serializer shows them.
async fn json(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<&str> = rows.iter().map(|r| r.user_id.as_str()).collect();
    let (rendered, owners) = tokio::try_join!(render(pool, rows, None), owners(pool, &ids))?;
    Ok(rendered
        .into_iter()
        .zip(rows)
        .map(|(mut v, r)| {
            if let Some(m) = v.as_object_mut() {
                m.shift_remove("is_current_team");
            }
            with_owner(v, &r.user_id, &owners)
        })
        .collect())
}

/// `GET reviews/timesheets/`.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let raw = raw.as_deref();
    let mut w = filters(&scope, raw, "t");
    for (param, op) in [("date_from", ">="), ("date_to", "<=")] {
        let Some(value) = query_last(raw, param).filter(|v| !v.is_empty()) else { continue };
        let day = iso_date(&value).ok_or_else(|| ApiError::bad(format!("Invalid {param}. Use YYYY-MM-DD.")))?;
        w.and(format!("t.entry_date {op} ?"), [Arg::Date(day)]);
    }
    w.search(&["u.full_name", "u.muid"], PageQuery::parse(raw).search.as_deref());
    let select = select();
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SortMap(&[("created_at", &["t.created_at"]), ("entry_date", &["t.entry_date"])]),
        tiebreak: "t.id",
        default_order: "t.created_at DESC, t.id",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data = json(&st.core.pool, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

async fn find(pool: &MySqlPool, scope: &Scope, id: &str) -> sqlx::Result<Option<Row>> {
    let mut w = Where::default();
    w.and("t.id = ?", [Arg::Str(id.to_owned())]);
    scope.filter(&mut w, "t.team_id");
    let sql = format!("{SELECT} WHERE {} LIMIT 1", w.sql());
    platform::bind_args!(sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(pool).await
}

async fn one_json(pool: &MySqlPool, row: Row) -> sqlx::Result<Value> {
    Ok(json(pool, std::slice::from_ref(&row)).await?.pop().unwrap_or(Value::Null))
}

/// `GET reviews/timesheets/{id}/review/`.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let row = find(&st.core.pool, &scope, &id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    Ok(ok(&one_json(&st.core.pool, row).await?))
}

/// `PATCH reviews/timesheets/{id}/review/`: the note, its author and time.
pub async fn note(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    if body.get("action").is_some() {
        return Err(ApiError::bad(
            "Daily timesheets no longer require approval; they count as soon as they are submitted. Send review_note to \
             comment on one.",
        ));
    }
    let note = note_form(body.get("review_note")).map_err(ApiError::bad)?;
    let mut tx = st.core.pool.begin().await?;
    let mut w = Where::default();
    w.and("t.id = ?", [Arg::Str(id)]);
    scope.filter(&mut w, "t.team_id");
    let sql = format!("SELECT t.id, t.user_id FROM intern_daily_timesheet t WHERE {} FOR UPDATE", w.sql());
    let found: Option<(String, String)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(&mut *tx).await?;
    let Some((id, owner)) = found else { return Err(ApiError::bad(NOT_FOUND)) };
    if let Some(text) = self_review_error(&owner, &scope.actor, "timesheet") {
        return Err(ApiError::bad(text));
    }
    let now = st.now();
    sqlx::query("UPDATE intern_daily_timesheet SET review_note = ?, reviewed_by = ?, reviewed_at = ?, updated_at = ? WHERE id = ?")
        .bind(&note)
        .bind(&scope.actor)
        .bind(now)
        .bind(now)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let row =
        find(&st.core.pool, &Scope { admin: true, ..scope }, &id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    Ok(ok_with(&Message::general("Review note saved."), &one_json(&st.core.pool, row).await?))
}
