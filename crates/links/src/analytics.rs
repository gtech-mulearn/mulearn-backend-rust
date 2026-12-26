//! `GET get-analytics/{url_id}/` (`UrlAnalyticsAPI.get`): a link's clicks,
//! counted per browser, platform, device, source, IP address, city, region
//! and country, and one `[time, 1]` pair per click.
//!
//! The counts come from one `GROUP BY` query over the link's clicks
//! (compared byte for byte, as Python's dict keys were; a missing value is
//! the key `"null"`), each map's keys in the order of their first click;
//! the series is in click order, oldest first (W5-URL-8: Django's order was
//! the index's). `created_on` is always the link's own creation date
//! (W5-URL-8: Django took one click's). The IP address counts are kept and
//! computed in SQL (W5-URL-2, owner decision Q6). An unknown link is
//! Django's 400 with `statusCode` 404, "Short URL not found".

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::permission::Permission;
use serde_json::{Map, Value, json};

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

/// The count query: one branch per dimension over the link's clicks.
fn counts_sql() -> String {
    let branches: Vec<String> = DIMENSIONS
        .iter()
        .enumerate()
        .map(|(n, (_, col))| {
            format!(
                "SELECT {n} AS d, {col} COLLATE utf8mb4_0900_bin AS v, COUNT(*) AS n, MIN(created_at) AS f \
                 FROM c GROUP BY v"
            )
        })
        .collect();
    format!(
        "WITH c AS (SELECT * FROM url_shortener_tracker WHERE url_shortener_id = ?) \
         SELECT d, v, n FROM ({}) x ORDER BY d, f, v",
        branches.join(" UNION ALL ")
    )
}

/// The count maps from `(dimension, value, clicks)` rows in their order: a
/// missing value is the key `"null"`.
///
/// ```
/// let maps = links::analytics::maps(vec![(0, Some("Chrome".into()), 2), (0, None, 1), (7, Some("IN".into()), 3)]);
/// assert_eq!(serde_json::Value::Object(maps[0].clone()), serde_json::json!({"Chrome": 2, "null": 1}));
/// assert!(maps[1].is_empty());
/// assert_eq!(maps[7]["IN"], 3);
/// ```
pub fn maps(rows: Vec<(i64, Option<String>, i64)>) -> Vec<Map<String, Value>> {
    let mut maps = vec![Map::new(); DIMENSIONS.len()];
    for (d, value, n) in rows {
        let Some(map) = usize::try_from(d).ok().and_then(|d| maps.get_mut(d)) else { continue };
        let key = value.unwrap_or_else(|| "null".to_owned());
        let before = map.get(&key).and_then(Value::as_i64).unwrap_or(0);
        map.insert(key, Value::from(before + n));
    }
    maps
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
    let rows: Vec<(i64, Option<String>, i64)> =
        sqlx::query_as(sqlx::AssertSqlSafe(counts_sql())).bind(&link.id).fetch_all(&st.core.pool).await?;
    let clicks: Vec<NaiveDateTime> =
        sqlx::query_scalar("SELECT created_at FROM url_shortener_tracker WHERE url_shortener_id = ? ORDER BY created_at, id")
            .bind(&link.id)
            .fetch_all(&st.core.pool)
            .await?;
    Ok(ok(&answer(link, maps(rows), &clicks)))
}

/// The answer, in Django's key order.
fn answer(link: Link, maps: Vec<Map<String, Value>>, clicks: &[NaiveDateTime]) -> Value {
    let mut out = Map::new();
    out.insert("total_clicks".to_owned(), Value::from(clicks.len()));
    out.insert("created_on".to_owned(), Value::String(link.created_at.format("%Y-%m-%d").to_string()));
    for ((name, _), map) in DIMENSIONS.iter().zip(maps) {
        out.insert((*name).to_owned(), Value::Object(map));
    }
    let series: Vec<Value> = clicks.iter().map(|at| json!([click_time(*at), 1])).collect();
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
        let v = answer(link, maps(vec![(4, Some("10.0.0.1".into()), 2)]), &[at(9), at(10)]);
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "total_clicks", "created_on", "browsers", "platforms", "devices", "sources", "ip_address", "city",
                "region", "countries", "time_based_data", "long_url", "short_url", "title", "created_by", "updated_by",
                "updated_at"
            ]
        );
        assert_eq!((v["total_clicks"].clone(), v["created_on"].clone()), (json!(2), json!("2026-12-17")));
        assert_eq!(v["ip_address"], json!({"10.0.0.1": 2}));
        assert_eq!(v["time_based_data"], json!({"all_time": [["2026-12-20T09:00:00.000Z", 1], ["2026-12-20T10:00:00.000Z", 1]]}));
        assert_eq!((v["updated_at"].clone(), v["created_by"].clone()), (json!("2026-12-20"), json!("A")));
    }

    #[test]
    fn the_count_query_has_one_branch_per_map_and_binds_once() {
        let sql = counts_sql();
        assert_eq!(sql.matches("UNION ALL").count(), DIMENSIONS.len() - 1);
        assert_eq!(sql.matches('?').count(), 1);
        assert!(sql.contains("referrer COLLATE utf8mb4_0900_bin") && sql.ends_with("ORDER BY d, f, v"));
    }

    #[test]
    fn a_null_and_a_null_named_value_share_their_key() {
        let maps = maps(vec![(3, None, 1), (3, Some("null".into()), 2), (9, Some("x".into()), 1)]);
        assert_eq!(maps[3]["null"], 3);
        assert_eq!(maps.len(), DIMENSIONS.len());
    }
}
