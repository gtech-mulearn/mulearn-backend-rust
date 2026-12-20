//! `GET push/admin/audience-options/`: the picker behind a campaign's
//! audience: role titles, interest groups, colleges or people, searchable
//! and paged (`pageIndex`, `perPage` 1..50). People page by keyset: the
//! previous page's `nextCursor` comes back as `after`.
//!
//! Changes from Django:
//! - People are matched by muid **prefix** (the unique index) and by full
//!   name only from 3 characters; Django scanned every user for each
//!   keystroke (W2-NTF-17).
//! - Suspended accounts are not offered: a campaign never reaches them
//!   (W2-NTF-13).
//!
//! Private profiles are still listed: the picker is a team tool (W2-NTF-27,
//! kept as Django).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::pagination::query_last;
use platform::py;
use platform::search::{like_contains, like_prefix};
use platform::sql::{Arg, Where};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::NotifyState;
use crate::team::require;

/// Default and largest page.
const PER_PAGE: (i64, i64) = (25, 50);
/// Full names are searched from this many characters.
const NAME_SEARCH_MIN: usize = 3;
/// The people every campaign can reach (W2-NTF-13).
const ACTIVE_USER: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL";

/// The query string, read as Django did.
#[derive(Debug, PartialEq, Eq)]
pub struct Ask {
    /// `type`, stripped.
    pub kind: String,
    /// `search`, stripped.
    pub search: String,
    /// `after`, stripped.
    pub after: String,
    /// 1-based; a bad value means 1.
    pub page_index: i64,
    /// 1..50; a bad value means 25.
    pub per_page: i64,
}

impl Ask {
    /// Parses `raw`: each key's last value, `int()` as Python, out-of-range
    /// numbers clamped.
    pub fn parse(raw: Option<&str>) -> Self {
        let text = |key| query_last(raw, key).map(|v| py::strip(&v).to_owned()).unwrap_or_default();
        let number = |key, default: i64| {
            let v = query_last(raw, key).filter(|v| !v.is_empty());
            v.map_or(Some(i128::from(default)), |v| py::int(&v)).unwrap_or(i128::from(default))
        };
        let clamp = |n: i128, lo: i64, hi: i64| i64::try_from(n.clamp(i128::from(lo), i128::from(hi))).unwrap_or(lo);
        Self {
            kind: text("type"),
            search: text("search"),
            after: text("after"),
            page_index: clamp(number("pageIndex", 1), 1, i64::MAX),
            per_page: clamp(number("perPage", PER_PAGE.0), 1, PER_PAGE.1),
        }
    }

    /// `LIMIT ? OFFSET ?` values: one row past the page, to know if there
    /// is a next one.
    fn window(&self) -> [Arg; 2] {
        let offset = (self.page_index - 1).saturating_mul(self.per_page);
        [Arg::Int(self.per_page + 1), Arg::Int(offset)]
    }
}

/// One option: its audience id and label.
#[derive(sqlx::FromRow)]
struct Row {
    id: Option<String>,
    name: Option<String>,
    code: Option<String>,
}

/// The rows of one page and whether more follow.
async fn page(pool: &MySqlPool, sql: &str, w: &Where, extra: &[Arg], per_page: i64) -> sqlx::Result<(Vec<Row>, bool)> {
    let q = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql.replace("{where}", &w.sql())));
    let mut rows: Vec<Row> = bind_args!(q, w.args().iter().chain(extra).cloned()).fetch_all(pool).await?;
    let more = rows.len() > usize::try_from(per_page).unwrap_or(usize::MAX);
    rows.truncate(usize::try_from(per_page).unwrap_or(usize::MAX));
    Ok((rows, more))
}

/// `"title (code)"`, or the title alone.
fn labelled(name: String, code: Option<&str>) -> String {
    match code {
        Some(c) if !c.is_empty() => format!("{name} ({c})"),
        _ => name,
    }
}

/// Options of a page, skipping rows with no name, as Django.
fn options(rows: Vec<Row>) -> Vec<Value> {
    rows.into_iter()
        .filter_map(|r| {
            let name = r.name.filter(|n| !n.is_empty())?;
            let label = labelled(name.clone(), r.code.as_deref());
            Some(json!({"id": r.id.unwrap_or(name), "label": label}))
        })
        .collect()
}

/// `GET push/admin/audience-options/`.
///
/// # Errors
/// No access, an unknown `type`, or the database fails.
pub async fn audience_options(
    State(st): State<NotifyState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let ask = Ask::parse(raw.as_deref());
    let pool = &st.core.pool;
    let search = (!ask.search.is_empty()).then_some(ask.search.as_str());
    let mut w = Where::default();
    let mut next_cursor = None;
    let (options, has_next) = match ask.kind.as_str() {
        "roles" => {
            w.search(&["title"], search);
            let sql = "SELECT NULL AS id, title AS name, NULL AS code FROM (SELECT DISTINCT title FROM role \
                       WHERE {where}) t ORDER BY title LIMIT ? OFFSET ?";
            let (rows, more) = page(pool, sql, &w, &ask.window(), ask.per_page).await?;
            (options(rows), more)
        }
        "igs" => {
            w.search(&["name"], search);
            let sql =
                "SELECT id, name, NULL AS code FROM interest_group WHERE {where} ORDER BY name, id LIMIT ? OFFSET ?";
            let (rows, more) = page(pool, sql, &w, &ask.window(), ask.per_page).await?;
            (options(rows), more)
        }
        "colleges" => {
            w.and("org_type = 'College'", []).search(&["title", "code"], search);
            let sql =
                "SELECT id, title AS name, code FROM organization WHERE {where} ORDER BY title, id LIMIT ? OFFSET ?";
            let (rows, more) = page(pool, sql, &w, &ask.window(), ask.per_page).await?;
            (options(rows), more)
        }
        "muids" => {
            let (rows, more) = people(pool, &ask, &mut w).await?;
            let options: Vec<Value> = rows
                .into_iter()
                .filter_map(|r| {
                    let muid = r.id?;
                    let label =
                        r.name.filter(|n| !n.is_empty()).map_or_else(|| muid.clone(), |n| format!("{n} ({muid})"));
                    Some(json!({"id": muid, "label": label}))
                })
                .collect();
            if more {
                next_cursor = options.last().map(|o| o["id"].clone());
            }
            (options, more)
        }
        _ => return Err(ApiError::bad("type must be one of roles, igs, colleges, muids.")),
    };
    Ok(ok(&json!({
        "options": options,
        "pagination": {"pageIndex": ask.page_index, "perPage": ask.per_page, "hasNext": has_next, "nextCursor": next_cursor},
    })))
}

/// People by muid order: after the cursor when one is given, else by page.
async fn people(pool: &MySqlPool, ask: &Ask, w: &mut Where) -> sqlx::Result<(Vec<Row>, bool)> {
    w.and(format!("u.muid IS NOT NULL AND u.muid <> '' AND {ACTIVE_USER}"), []);
    if !ask.search.is_empty() {
        let mut term = String::from("(u.muid LIKE ?");
        let mut args = vec![Arg::Str(like_prefix(&ask.search))];
        if ask.search.chars().count() >= NAME_SEARCH_MIN {
            term.push_str(" OR u.full_name LIKE ?");
            args.push(Arg::Str(like_contains(&ask.search)));
        }
        term.push(')');
        w.and(term, args);
    }
    let base = "SELECT u.muid AS id, u.full_name AS name, NULL AS code FROM `user` u WHERE {where} ORDER BY u.muid";
    if ask.after.is_empty() {
        page(pool, &format!("{base} LIMIT ? OFFSET ?"), w, &ask.window(), ask.per_page).await
    } else {
        w.and("u.muid > ?", [Arg::Str(ask.after.clone())]);
        page(pool, &format!("{base} LIMIT ?"), w, &[Arg::Int(ask.per_page + 1)], ask.per_page).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_is_read_as_django() {
        let a = Ask::parse(Some("type=+roles+&search=%20ad%20&pageIndex=0&perPage=500&after="));
        assert_eq!((a.kind.as_str(), a.search.as_str(), a.page_index, a.per_page), ("roles", "ad", 1, 50));
        let a = Ask::parse(Some("pageIndex=x&perPage=&perPage=1_0"));
        assert_eq!((a.page_index, a.per_page), (1, 10));
        let a = Ask::parse(Some("perPage=abc&pageIndex=99999999999999999999999"));
        assert_eq!((a.page_index, a.per_page), (i64::MAX, 25));
        assert_eq!(Ask::parse(None).per_page, 25);
        assert_eq!(Ask::parse(Some("pageIndex=3&perPage=10")).window(), [Arg::Int(11), Arg::Int(20)]);
        assert_eq!(Ask::parse(Some(&format!("pageIndex={}", i64::MAX))).window()[1], Arg::Int(i64::MAX));
    }

    #[test]
    fn labels_follow_django() {
        let row = |id: Option<&str>, name: Option<&str>, code: Option<&str>| Row {
            id: id.map(str::to_owned),
            name: name.map(str::to_owned),
            code: code.map(str::to_owned),
        };
        let got = options(vec![
            row(Some("1"), Some("CET"), Some("CET01")),
            row(Some("2"), Some("MEC"), Some("")),
            row(Some("3"), Some(""), Some("X")),
            row(None, Some("Admins"), None),
        ]);
        assert_eq!(
            got,
            [
                json!({"id": "1", "label": "CET (CET01)"}),
                json!({"id": "2", "label": "MEC"}),
                json!({"id": "Admins", "label": "Admins"}),
            ]
        );
    }
}
