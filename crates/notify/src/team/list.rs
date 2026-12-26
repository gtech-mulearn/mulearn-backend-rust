//! `GET notification/broadcast/list/all/`: every announcement, newest
//! first, system ones included, each with its target's name and source.
//!
//! Without `page` and `page_size` the answer is the bare list (Django's
//! shape, kept); with either it is `{count, page, page_size, results}`.
//!
//! Optional filters narrow both shapes and the count (Django PR #3538), and
//! are checked in this order: `search` (title or description contains it,
//! any case), `status` (`live` or `expired`), `source` (one of
//! [`SOURCES`], as each row's `source` shows).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::pagination::query_last;
use platform::py;
use platform::sql::{Arg, Where};
use serde_json::{Value, json};

use super::require;
use super::rows::{BroadcastRow, Names, ORDER, SELECT, SOURCE_SQL, SOURCES};
use crate::NotifyState;
use crate::paging::{offset, page_and_size};

/// A `status` that is neither `live` nor `expired`.
pub const BAD_STATUS: &str = "status must be live or expired";

/// The query's filters as a `WHERE` clause on alias `b`, at `now` (UTC).
/// An empty or blank value is no filter, as in Django.
///
/// ```
/// use notify::team::list::filters;
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(0, 0, 0).unwrap();
/// assert_eq!(filters(Some("status=%20&source="), now).unwrap().sql(), "TRUE");
/// assert_eq!(filters(Some("status=expired"), now).unwrap().sql(), "b.expires_at <= ?");
/// assert_eq!(filters(Some("status=soon"), now).unwrap_err(), "status must be live or expired");
/// ```
///
/// # Errors
/// Django's message for a bad `status` or `source`.
pub fn filters(raw: Option<&str>, now: NaiveDateTime) -> Result<Where, String> {
    let param = |key: &str| query_last(raw, key).map(|v| py::strip(&v).to_owned()).filter(|v| !v.is_empty());
    let mut w = Where::default();
    w.search(&["b.title", "b.description"], param("search").as_deref());
    match param("status").as_deref() {
        None => {}
        // `expires_at` is NOT NULL, so Django's "no expiry" branch is empty.
        Some("live") => {
            w.and("b.expires_at > ?", [Arg::Time(now)]);
        }
        Some("expired") => {
            w.and("b.expires_at <= ?", [Arg::Time(now)]);
        }
        Some(_) => return Err(BAD_STATUS.into()),
    }
    if let Some(source) = param("source") {
        if !SOURCES.contains(&source.as_str()) {
            return Err(format!("source must be one of {}", SOURCES.join(", ")));
        }
        w.and(format!("{SOURCE_SQL} = ?"), [Arg::Str(source)]);
    }
    Ok(w)
}

/// `GET notification/broadcast/list/all/`.
///
/// # Errors
/// No access, a bad filter (400 with Django's message), or the database
/// fails.
pub async fn list(State(st): State<NotifyState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let raw = raw.as_deref();
    let w = filters(raw, platform::time::now_micros()).map_err(ApiError::bad)?;
    let (clause, args) = (w.sql(), w.args().to_vec());
    let mut conn = st.core.pool.acquire().await?;
    if query_last(raw, "page").is_none() && query_last(raw, "page_size").is_none() {
        let sql = format!("{SELECT} WHERE {clause} ORDER BY {ORDER}");
        let rows: Vec<BroadcastRow> =
            platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args).fetch_all(&mut *conn).await?;
        let names = Names::load(&mut conn, &rows).await?;
        return Ok(ok(&shown(&rows, &names)));
    }
    let (page, page_size) = page_and_size(raw);
    let count_sql = format!("SELECT COUNT(*) FROM broadcast_notification b WHERE {clause}");
    let count: i64 = platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(count_sql)), args.clone())
        .fetch_one(&mut *conn)
        .await?;
    let rows: Vec<BroadcastRow> = match offset(page, page_size) {
        // A page past any possible row needs no query (Django answered 500).
        None => Vec::new(),
        Some(skip) => {
            let sql = format!("{SELECT} WHERE {clause} ORDER BY {ORDER} LIMIT ? OFFSET ?");
            platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args)
                .bind(page_size)
                .bind(skip)
                .fetch_all(&mut *conn)
                .await?
        }
    };
    let names = Names::load(&mut conn, &rows).await?;
    Ok(ok(&json!({"count": count, "page": page, "page_size": page_size, "results": shown(&rows, &names)})))
}

/// The admin rows.
fn shown(rows: &[BroadcastRow], names: &Names) -> Vec<Value> {
    rows.iter().map(|r| r.admin_json(names)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(10, 0, 0).unwrap()
    }

    #[test]
    fn filters_combine_in_djangos_order_with_its_messages() {
        let w = filters(Some("search=%20a_b%20&status=live&source=event"), now()).unwrap();
        assert_eq!(
            w.sql(),
            format!("(b.title LIKE ? OR b.description LIKE ?) AND b.expires_at > ? AND {SOURCE_SQL} = ?")
        );
        let pattern = Arg::Str("%a\\_b%".into());
        assert_eq!(w.args(), [pattern.clone(), pattern, Arg::Time(now()), Arg::Str("event".into())]);
        for source in SOURCES {
            assert!(filters(Some(&format!("source={source}")), now()).is_ok(), "{source}");
        }
        let bad_source = "source must be one of team, learning_circle, event, project, system";
        assert_eq!(filters(Some("source=Team"), now()).unwrap_err(), bad_source, "exact, as Django's `in`");
        assert_eq!(filters(Some("status=Live"), now()).unwrap_err(), BAD_STATUS);
        assert_eq!(filters(Some("status=soon&source=x"), now()).unwrap_err(), BAD_STATUS, "status first");
        assert_eq!(filters(Some("search=x&source=x"), now()).unwrap_err(), bad_source);
        assert_eq!(filters(Some("status=x&status=expired"), now()).unwrap().sql(), "b.expires_at <= ?", "the last");
        assert_eq!(filters(None, now()).unwrap().sql(), "TRUE");
    }
}
