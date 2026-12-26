//! `GET kkem/users/` (`KKEMBulkKarmaAPI`): every member (see
//! [`super::partner`]), optionally only those with a karma log updated
//! since `from_datetime` (`%Y-%m-%dT%H:%M:%S`, UTC).
//!
//! The list is read in keyset pages of [`PAGE_ROWS`] links ordered by
//! `user.id`, each page with two grouped reads over its own users, and
//! written as one envelope while it is read (W5-KKM-22). A bad
//! `from_datetime` is a 400 with Django's text (W5-KKM-14). A member with
//! two verified links is listed twice, as on Django.

use std::fmt::Write as _;

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::{NaiveDateTime, NaiveTime};
use platform::db::ACTIVE;
use platform::pagination::query_last;
use platform::time::strptime_ymd;
use platform::{ApiError, ApiResult};
use sqlx::MySqlPool;
use tokio::sync::mpsc;

use super::partner::{MEMBER_COLUMNS, MEMBER_FROM, Member, items};
use crate::IntegrationsState;

/// Links per page.
pub const PAGE_ROWS: usize = 500;

/// A `from_datetime` that does not parse.
pub const BAD_DATETIME: &str = "Invalid datetime format";

/// The envelope before the list.
const HEAD: &str = r#"{"hasError":false,"statusCode":200,"message":{"general":[]},"response":["#;

/// The envelope after the list.
const TAIL: &str = "]}";

/// `datetime.strptime(text, "%Y-%m-%dT%H:%M:%S")`: four year digits, the
/// other fields one or two digits (the day may be space-padded), `T` in
/// either case.
///
/// ```
/// use integrations::kkem::bulk::from_datetime;
/// let t = |s| from_datetime(s).map(|d| d.to_string());
/// assert_eq!(t("2026-01-05T07:08:09").as_deref(), Some("2026-01-05 07:08:09"));
/// assert_eq!(t("2026-1-5t7:8:9").as_deref(), Some("2026-01-05 07:08:09"));
/// for bad in ["2026-01-05", "2026-01-05 07:08:09", "2026-01-05T24:00:00", "2026-01-05T07:60:00",
///             "2026-01-05T07:08:60", "2026-02-30T00:00:00", "2026-01-05T07:08:09Z", "2026-01-05T7:8", "2026-01-05T007:08:09"] {
///     assert_eq!(from_datetime(bad), None, "{bad}");
/// }
/// ```
pub fn from_datetime(text: &str) -> Option<NaiveDateTime> {
    let (date, time) = text.split_once(['T', 't'])?;
    let date = strptime_ymd(date)?;
    let mut parts = time.split(':');
    let mut field = |max: u32| -> Option<u32> {
        let p = parts.next()?;
        let ok = (1..=2).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
        p.parse().ok().filter(|n| ok && *n <= max)
    };
    let (h, m, s) = (field(23)?, field(59)?, field(59)?);
    if parts.next().is_some() {
        return None;
    }
    Some(date.and_time(NaiveTime::from_hms_opt(h, m, s)?))
}

/// The pages of the list.
struct Pages {
    pool: MySqlPool,
    dwms_id: String,
    since: Option<NaiveDateTime>,
    after: Option<(String, String)>,
    done: bool,
}

impl Pages {
    /// The next page's members, or `None` after the last.
    async fn next(&mut self) -> sqlx::Result<Option<Vec<Member>>> {
        if self.done {
            return Ok(None);
        }
        let mut sql = format!("SELECT {MEMBER_COLUMNS} {MEMBER_FROM} AND {ACTIVE}");
        if self.since.is_some() {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM karma_activity_log k WHERE k.user_id = u.id AND k.updated_at >= ?)",
            );
        }
        if self.after.is_some() {
            sql.push_str(" AND (u.id > ? OR (u.id = ? AND a.id > ?))");
        }
        let _ = write!(sql, " ORDER BY u.id, a.id LIMIT {PAGE_ROWS}");
        let mut q = sqlx::query_as::<_, Member>(sqlx::AssertSqlSafe(sql)).bind(&self.dwms_id);
        if let Some(since) = self.since {
            q = q.bind(since);
        }
        if let Some((user, link)) = &self.after {
            q = q.bind(user).bind(user).bind(link);
        }
        let page = q.fetch_all(&self.pool).await?;
        self.done = page.len() < PAGE_ROWS;
        self.after = page.last().map(|m| (m.id.clone(), m.link_id.clone()));
        Ok((!page.is_empty()).then_some(page))
    }
}

/// The JSON text of one page's items, each after a comma unless it is the
/// list's first.
async fn chunk(pool: &MySqlPool, members: &[Member], first: &mut bool) -> sqlx::Result<String> {
    let mut text = String::new();
    for item in items(pool, members).await? {
        if !std::mem::take(first) {
            text.push(',');
        }
        text.push_str(&item.to_string());
    }
    Ok(text)
}

/// Writes the pages after the first into `tx`; a failed page ends the body
/// early (the client sees a cut answer) and is logged.
async fn write(mut pages: Pages, mut first: bool, tx: mpsc::Sender<Bytes>) {
    loop {
        let text = match pages.next().await {
            Ok(Some(members)) => chunk(&pages.pool, &members, &mut first).await,
            Ok(None) => break,
            Err(e) => Err(e),
        };
        match text {
            Ok(text) => {
                if tx.send(Bytes::from(text)).await.is_err() {
                    return;
                }
            }
            Err(e) => {
                tracing::error!(error = ?e, "kkem: member list failed");
                return;
            }
        }
    }
    let _ = tx.send(Bytes::from_static(TAIL.as_bytes())).await;
}

/// `GET users/`.
pub async fn bulk(
    State(st): State<IntegrationsState>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let dwms = super::partner(&st.core.pool, &headers).await?;
    let since = match query_last(raw.as_deref(), "from_datetime").filter(|t| !t.is_empty()) {
        Some(text) => Some(from_datetime(&text).ok_or_else(|| ApiError::bad(BAD_DATETIME))?),
        None => None,
    };
    let pool = st.core.pool.clone();
    let mut pages = Pages { pool: pool.clone(), dwms_id: dwms.id, since, after: None, done: false };
    // The first page is read before answering, so a failing query is a 500.
    let mut first = true;
    let mut head = String::from(HEAD);
    if let Some(members) = pages.next().await? {
        head.push_str(&chunk(&pool, &members, &mut first).await?);
    }
    let (tx, rx) = mpsc::channel::<Bytes>(4);
    tx.send(Bytes::from(head)).await.map_err(ApiError::internal)?;
    tokio::spawn(write(pages, first, tx));
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (Ok::<_, std::convert::Infallible>(chunk), rx))
    }));
    Ok(([(CONTENT_TYPE, "application/json")], body).into_response())
}
