//! `GET get-analytics/{url_id}/` (`UrlAnalyticsAPI.get`): a link's clicks,
//! counted per browser, platform, device, source, IP address, city, region
//! and country, and one `[time, 1]` pair per click.
//!
//! One query reads the link's clicks in order, oldest first; the counts are
//! made from those rows in Rust (values compared byte for byte, as Python's
//! dict keys were; a missing value is the key `"null"`), each map's keys in
//! the order of their first click, ties by value; the series is in click
//! order (W5-URL-8: Django's order was the index's). Eight `GROUP BY`s in
//! MySQL took 8 times longer than reading the rows, because nearly every
//! click has its own IP address. `created_on` is always the link's own
//! creation date (W5-URL-8: Django took one click's). The IP address counts
//! are kept (W5-URL-2, owner decision Q6). An unknown link is Django's 400
//! with `statusCode` 404, "Short URL not found".

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::permission::Permission;
use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::LinksState;

/// The answer's count maps, in Django's key order, each with the click
/// column it counts.
pub const DIMENSIONS: [(&str, &str); 8] = [
    ("browsers", "browser"),
    ("platforms", "operating_system"),
    ("devices", "device_type"),
    ("sources", "referrer"),
    ("ip_address", "ip_address"),
    ("city", "city"),
    ("region", "region"),
    ("countries", "country"),
];

/// The link and its people.
#[derive(Debug, sqlx::FromRow)]
struct Link {
    id: String,
    title: String,
    short_url: String,
    long_url: String,
    created_by: Option<String>,
    updated_by: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

/// One click: when it happened and its values, in [`DIMENSIONS`] order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Click {
    /// `created_at`.
    pub at: NaiveDateTime,
    /// The counted columns, `None` where the column is `NULL`.
    pub values: [Option<String>; DIMENSIONS.len()],
}

/// The click query: the counted columns of the link's clicks, oldest first.
fn clicks_sql() -> String {
    let cols: Vec<&str> = DIMENSIONS.iter().map(|(_, col)| *col).collect();
    format!(
        "SELECT created_at, {} FROM url_shortener_tracker WHERE url_shortener_id = ? ORDER BY created_at, id",
        cols.join(", ")
    )
}

/// The count maps of `clicks`: a missing value is the key `"null"`, and each
/// map's keys come in the order of their first click, ties by value with a
/// missing value first (as `ORDER BY MIN(created_at), value` in MySQL).
///
/// ```
/// use links::analytics::{Click, maps};
/// let at = |h| chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_opt(h, 0, 0).unwrap();
/// let click = |h, browser: Option<&str>| {
///     let mut values: [Option<String>; 8] = Default::default();
///     values[0] = browser.map(str::to_owned);
///     Click { at: at(h), values }
/// };
/// let maps = maps(&[click(9, Some("Edge")), click(10, Some("Chrome")), click(11, None), click(12, Some("Chrome"))]);
/// assert_eq!(serde_json::Value::Object(maps[0].clone()), serde_json::json!({"Edge": 1, "Chrome": 2, "null": 1}));
/// assert_eq!(maps[0].keys().collect::<Vec<_>>(), ["Edge", "Chrome", "null"]);
/// assert_eq!(maps[7]["null"], 4);
/// ```
#[must_use]
pub fn maps(clicks: &[Click]) -> Vec<Map<String, Value>> {
    (0..DIMENSIONS.len())
        .map(|d| {
            let mut seen: HashMap<&str, ((NaiveDateTime, Option<&str>), i64)> = HashMap::new();
            for click in clicks {
                let raw = click.values[d].as_deref();
                let entry = seen.entry(raw.unwrap_or("null")).or_insert(((click.at, raw), 0));
                entry.0 = entry.0.min((click.at, raw));
                entry.1 += 1;
            }
            let mut keys: Vec<_> = seen.into_iter().collect();
            keys.sort_by(|a, b| a.1.0.cmp(&b.1.0));
            keys.into_iter().map(|(key, (_, n))| (key.to_owned(), Value::from(n))).collect()
        })
        .collect()
}

/// A click's time as Django wrote it: UTC to the millisecond, then `Z`.
///
/// ```
/// let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_opt(10, 0, 5).unwrap();
/// assert_eq!(links::analytics::click_time(at), "2026-12-20T10:00:05.000Z");
/// ```
pub fn click_time(at: NaiveDateTime) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// `GET get-analytics/{url_id}/`.
pub async fn analytics(State(st): State<LinksState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ShortLinkManage).await?;
    let link: Option<Link> = sqlx::query_as(
        "SELECT s.id, s.title, s.short_url, s.long_url, cu.full_name AS created_by, uu.full_name AS updated_by, \
         s.created_at, s.updated_at FROM url_shortener s \
         JOIN `user` cu ON cu.id = s.created_by JOIN `user` uu ON uu.id = s.updated_by WHERE s.id = ?",
    )
    .bind(&id)
    .fetch_optional(&st.core.pool)
    .await?;
    let Some(link) = link else { return Err(ApiError::coded(404, "Short URL not found")) };
    let rows = sqlx::query(sqlx::AssertSqlSafe(clicks_sql())).bind(&link.id).fetch_all(&st.core.pool).await?;
    let clicks = rows
        .iter()
        .map(|row| {
            let mut values: [Option<String>; DIMENSIONS.len()] = Default::default();
            for (i, value) in values.iter_mut().enumerate() {
                *value = row.try_get(i + 1)?;
            }
            Ok(Click { at: row.try_get(0)?, values })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    Ok(ok(&answer(link, maps(&clicks), &clicks)))
}

/// The answer, in Django's key order.
fn answer(link: Link, maps: Vec<Map<String, Value>>, clicks: &[Click]) -> Value {
    let mut out = Map::new();
    out.insert("total_clicks".to_owned(), Value::from(clicks.len()));
    out.insert("created_on".to_owned(), Value::String(link.created_at.format("%Y-%m-%d").to_string()));
    for ((name, _), map) in DIMENSIONS.iter().zip(maps) {
        out.insert((*name).to_owned(), Value::Object(map));
    }
    let series: Vec<Value> = clicks.iter().map(|c| json!([click_time(c.at), 1])).collect();
    out.insert("time_based_data".to_owned(), json!({"all_time": series}));
    out.insert("long_url".to_owned(), Value::String(link.long_url));
    out.insert("short_url".to_owned(), Value::String(link.short_url));
    out.insert("title".to_owned(), Value::String(link.title));
    out.insert("created_by".to_owned(), json!(link.created_by));
    out.insert("updated_by".to_owned(), json!(link.updated_by));
    out.insert("updated_at".to_owned(), Value::String(link.updated_at.format("%Y-%m-%d").to_string()));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    fn click(h: u32, d: usize, value: Option<&str>) -> Click {
        let mut values: [Option<String>; DIMENSIONS.len()] = Default::default();
        values[d] = value.map(str::to_owned);
        Click { at: at(h), values }
    }

    #[test]
    fn the_answer_keeps_djangos_keys_and_the_links_own_date() {
        let link = Link {
            id: "i".into(),
            title: "T".into(),
            short_url: "s".into(),
            long_url: "https://x.org".into(),
            created_by: Some("A".into()),
            updated_by: Some("B".into()),
            created_at: at(1) - chrono::Days::new(3),
            updated_at: at(2),
        };
        let clicks = [click(9, 4, Some("10.0.0.1")), click(10, 4, Some("10.0.0.1"))];
        let v = answer(link, maps(&clicks), &clicks);
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "total_clicks",
                "created_on",
                "browsers",
                "platforms",
                "devices",
                "sources",
                "ip_address",
                "city",
                "region",
                "countries",
                "time_based_data",
                "long_url",
                "short_url",
                "title",
                "created_by",
                "updated_by",
                "updated_at"
            ]
        );
        assert_eq!((v["total_clicks"].clone(), v["created_on"].clone()), (json!(2), json!("2026-12-17")));
        assert_eq!(v["ip_address"], json!({"10.0.0.1": 2}));
        assert_eq!(
            v["time_based_data"],
            json!({"all_time": [["2026-12-20T09:00:00.000Z", 1], ["2026-12-20T10:00:00.000Z", 1]]})
        );
        assert_eq!((v["updated_at"].clone(), v["created_by"].clone()), (json!("2026-12-20"), json!("A")));
    }

    #[test]
    fn the_click_query_reads_every_counted_column_once_in_click_order() {
        let sql = clicks_sql();
        assert_eq!(sql.matches('?').count(), 1);
        for (_, col) in DIMENSIONS {
            assert_eq!(sql.matches(&format!(" {col}")).count(), 1, "{col}");
        }
        assert!(sql.starts_with("SELECT created_at, browser, ") && sql.ends_with("ORDER BY created_at, id"));
    }

    #[test]
    fn a_null_and_a_null_named_value_share_their_key() {
        let maps = maps(&[click(1, 3, None), click(2, 3, Some("null")), click(3, 3, Some("null"))]);
        assert_eq!(maps[3]["null"], 3);
        assert_eq!(maps[3].len(), 1);
        assert_eq!(maps.len(), DIMENSIONS.len());
    }

    #[test]
    fn keys_follow_their_first_click_then_their_value_with_null_first() {
        // Same first second: a missing value, then values in byte order.
        let same = maps(&[click(5, 0, Some("b")), click(5, 0, Some("a")), click(5, 0, None), click(4, 0, Some("z"))]);
        assert_eq!(same[0].keys().collect::<Vec<_>>(), ["z", "null", "a", "b"]);
        // A merged "null" key takes its earliest member's place.
        let merged =
            maps(&[click(1, 0, Some("x")), click(2, 0, Some("null")), click(3, 0, Some("y")), click(0, 0, None)]);
        assert_eq!(merged[0].keys().collect::<Vec<_>>(), ["null", "x", "y"]);
        // In one second, a "null" string first: the missing value still puts the key before "a".
        let tied = maps(&[click(5, 0, Some("null")), click(5, 0, Some("a")), click(5, 0, None)]);
        assert_eq!(tied[0].keys().collect::<Vec<_>>(), ["null", "a"]);
        // Values are compared byte for byte.
        let bytes = maps(&[click(1, 0, Some("a")), click(2, 0, Some("A")), click(3, 0, Some("a "))]);
        assert_eq!(bytes[0].len(), 3);
    }
}
