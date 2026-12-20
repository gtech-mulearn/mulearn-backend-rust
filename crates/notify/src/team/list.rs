//! `GET notification/broadcast/list/all/`: every announcement, newest
//! first, system ones included, each with its target's name and source.
//!
//! Without `page` and `page_size` the answer is the bare list (Django's
//! shape, kept); with either it is `{count, page, page_size, results}`.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, ok};
use platform::pagination::query_last;
use serde_json::{Value, json};

use super::require;
use super::rows::{BroadcastRow, Names, ORDER, SELECT};
use crate::NotifyState;
use crate::paging::{offset, page_and_size};

/// `GET notification/broadcast/list/all/`.
pub async fn list(State(st): State<NotifyState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let raw = raw.as_deref();
    let mut conn = st.core.pool.acquire().await?;
    if query_last(raw, "page").is_none() && query_last(raw, "page_size").is_none() {
        let sql = format!("{SELECT} ORDER BY {ORDER}");
        let rows: Vec<BroadcastRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&mut *conn).await?;
        let names = Names::load(&mut conn, &rows).await?;
        return Ok(ok(&shown(&rows, &names)));
    }
    let (page, page_size) = page_and_size(raw);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM broadcast_notification").fetch_one(&mut *conn).await?;
    let rows: Vec<BroadcastRow> = match offset(page, page_size) {
        // A page past any possible row needs no query (Django answered 500).
        None => Vec::new(),
        Some(skip) => {
            let sql = format!("{SELECT} ORDER BY {ORDER} LIMIT ? OFFSET ?");
            sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(page_size).bind(skip).fetch_all(&mut *conn).await?
        }
    };
    let names = Names::load(&mut conn, &rows).await?;
    Ok(ok(&json!({"count": count, "page": page, "page_size": page_size, "results": shown(&rows, &names)})))
}

/// The admin rows.
fn shown(rows: &[BroadcastRow], names: &Names) -> Vec<Value> {
    rows.iter().map(|r| r.admin_json(names)).collect()
}
