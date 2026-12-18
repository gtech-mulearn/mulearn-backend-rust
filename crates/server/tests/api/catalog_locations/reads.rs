//! Access, the lists and one row against the test's own SQL, the referring
//! columns against the schema, and the pairs Django could not serve.

use axum::body::Body;
use axum::http::{StatusCode, header};
use catalog::locations::Level;
use chrono::NaiveDateTime;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use platform::time::drf_datetime;
use platform::token::INVALID_HEADER_MESSAGE;
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use super::{L, admin, cleanup, keys, seeded, someone};
use crate::common::{TestApp, request, settled, token};

/// One location as the test's own SQL reads it.
#[derive(sqlx::FromRow)]
struct Expected {
    id: String,
    name: String,
    country: Option<String>,
    state: Option<String>,
    zone: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
    created_by: Option<String>,
    updated_by: Option<String>,
}

/// Each level's rows with the names Django's serializers show.
fn oracle(level: Level) -> &'static str {
    match level {
        Level::Country => {
            "SELECT c.id, c.name, NULL AS country, NULL AS state, NULL AS zone, c.created_at, c.updated_at,
                    cu.full_name AS created_by, uu.full_name AS updated_by
             FROM country c JOIN `user` cu ON cu.id = c.created_by JOIN `user` uu ON uu.id = c.updated_by"
        }
        Level::State => {
            "SELECT s.id, s.name, c.name AS country, NULL AS state, NULL AS zone, s.created_at, s.updated_at,
                    cu.full_name AS created_by, uu.full_name AS updated_by
             FROM state s JOIN country c ON c.id = s.country_id
             JOIN `user` cu ON cu.id = s.created_by JOIN `user` uu ON uu.id = s.updated_by"
        }
        Level::Zone => {
            "SELECT z.id, z.name, c.name AS country, s.name AS state, NULL AS zone, z.created_at, z.updated_at,
                    cu.full_name AS created_by, uu.full_name AS updated_by
             FROM zone z JOIN state s ON s.id = z.state_id JOIN country c ON c.id = s.country_id
             JOIN `user` cu ON cu.id = z.created_by JOIN `user` uu ON uu.id = z.updated_by"
        }
        Level::District => {
            "SELECT d.id, d.name, c.name AS country, s.name AS state, z.name AS zone, d.created_at, d.updated_at,
                    cu.full_name AS created_by, uu.full_name AS updated_by
             FROM district d JOIN zone z ON z.id = d.zone_id JOIN state s ON s.id = z.state_id
             JOIN country c ON c.id = s.country_id
             JOIN `user` cu ON cu.id = d.created_by JOIN `user` uu ON uu.id = d.updated_by"
        }
    }
}

/// The rows `oracle(level) WHERE filter ORDER BY order` as list items.
async fn expected(pool: &MySqlPool, level: Level, filter: &str, order: &str, binds: &[String]) -> Value {
    let sql = format!("{} WHERE {filter} ORDER BY {order}", oracle(level));
    let mut query = sqlx::query_as::<_, Expected>(sqlx::AssertSqlSafe(sql));
    for b in binds {
        query = query.bind(b);
    }
    let rows = query.fetch_all(pool).await.unwrap();
    rows.into_iter()
        .map(|e| {
            let mut m = Map::new();
            m.insert("label".into(), json!(e.name));
            m.insert("value".into(), json!(e.id));
            for (key, name) in [("country", e.country), ("state", e.state), ("zone", e.zone)] {
                if level.ancestors().iter().any(|l| l.table() == key) {
                    m.insert(key.into(), json!(name));
                }
            }
            m.insert("created_at".into(), json!(drf_datetime(e.created_at)));
            m.insert("updated_at".into(), json!(drf_datetime(e.updated_at)));
            m.insert("created_by".into(), json!(e.created_by));
            m.insert("updated_by".into(), json!(e.updated_by));
            Value::Object(m)
        })
        .collect()
}

/// The list at `query` (one page of up to 1000) and its count equal the
/// oracle's rows, allowing for the other tests' writes.
async fn same_list(t: &TestApp, tok: &str, level: Level, query: &str, filter: &str, order: &str, binds: &[String]) {
    let path = format!("{L}/{}/?perPage=1000&{query}", level.path());
    settled(
        || async {
            let rows = expected(&t.pool, level, filter, order, binds).await;
            let count = rows.as_array().unwrap().len();
            json!({"data": rows, "count": count})
        },
        || async {
            let res = t.get(&path, Some(tok)).await;
            let body = res.ok();
            ((), json!({"data": body["data"], "count": body["pagination"]["count"]}))
        },
    )
    .await;
}

#[tokio::test]
async fn only_admins_get_in() {
    let Some(t) = TestApp::start().await else { return };
    let mark = "w1-loc-a-";
    cleanup(&t.pool, mark).await;
    let (admin, other) = (admin(&t.pool).await, someone(&t.pool).await);
    for level in Level::ALL {
        let all = format!("{L}/{}/", level.path());
        let refused = t.get(&all, Some(&token(&other))).await;
        assert_eq!((refused.status, refused.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));
        // Refused before the body is parsed: a valid, an empty and a broken one.
        let refused = t.json("POST", &all, Some(&token(&other)), &json!({"label": format!("{mark}never")})).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
        assert_eq!(t.json("POST", &all, Some(&token(&other)), &json!({})).await.status, StatusCode::FORBIDDEN);
        let broken = request("POST", &all, Some(&token(&other)))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{"))
            .unwrap();
        assert_eq!(t.call(broken).await.general(), Some(ROLE_REQUIRED_MESSAGE));
        let one = format!("{L}/{}/nope/", level.path());
        for method in ["PATCH", "DELETE"] {
            assert_eq!(t.json(method, &one, Some(&token(&other)), &json!({})).await.status, StatusCode::FORBIDDEN);
        }
        let bad = t.get(&all, Some("bad")).await;
        assert_eq!((bad.status, bad.json["statusCode"].clone()), (StatusCode::FORBIDDEN, json!(1000)));
        let none = t.get(&all, None).await;
        assert_eq!((none.status, none.json["statusCode"].clone()), (StatusCode::FORBIDDEN, json!(1000)));
        assert_eq!(none.general(), Some(INVALID_HEADER_MESSAGE));
        t.get(&all, Some(&token(&admin))).await.ok();
    }
}

#[tokio::test]
async fn lists_order_search_and_one_row() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let tok = token(&admin(pool).await);
    for level in Level::ALL {
        let a = match level {
            Level::Country => "c",
            Level::State => "s",
            Level::Zone => "z",
            Level::District => "d",
        };
        // By id (Django's paginator); a requested sort; an unknown key keeps
        // the default.
        let by_id = format!("{a}.id");
        same_list(&t, &tok, level, "", "TRUE", &by_id, &[]).await;
        same_list(&t, &tok, level, "sortBy=-label", "TRUE", &format!("{a}.name DESC, {a}.id"), &[]).await;
        same_list(&t, &tok, level, "sortBy=created_at", "TRUE", &format!("{a}.created_at, {a}.id"), &[]).await;
        same_list(&t, &tok, level, "sortBy=-updated_by", "TRUE", &format!("uu.full_name DESC, {a}.id"), &[]).await;
        same_list(&t, &tok, level, "sortBy=value", "TRUE", &by_id, &[]).await;
        if level != Level::Country {
            same_list(&t, &tok, level, "sortBy=country", "TRUE", &format!("c.name, {a}.id"), &[]).await;
        }
        if level == Level::District {
            same_list(&t, &tok, level, "sortBy=-zone", "TRUE", &format!("z.name DESC, {a}.id"), &[]).await;
        }
    }

    // Search: the district list matches zones and states, not countries.
    let zone = seeded(pool, "name", Level::Zone, "TRUE").await;
    let part: String = zone.chars().take(4).collect::<String>().to_lowercase();
    let searched = "(d.name LIKE ? OR z.name LIKE ? OR s.name LIKE ? OR cu.full_name LIKE ? OR uu.full_name LIKE ?)";
    let binds = vec![format!("%{part}%"); 5];
    let query = format!("search={}", crate::common::form_encode(&part));
    same_list(&t, &tok, Level::District, &query, searched, "d.id", &binds).await;
    let country =
        seeded(pool, "name", Level::Country, "EXISTS (SELECT 1 FROM state s WHERE s.country_id = t.id)").await;
    let query = format!("search={}", crate::common::form_encode(&country));
    let res = t.get(&format!("{L}/states/?{query}"), Some(&tok)).await;
    assert!(res.ok()["pagination"]["count"].as_u64() > Some(0), "states match their country");
    let binds = vec![format!("%{country}%"); 5];
    same_list(&t, &tok, Level::District, &query, searched, "d.id", &binds).await;
    let all: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM district").fetch_one(pool).await.unwrap();
    let res = t.get(&format!("{L}/districts/?{query}"), Some(&tok)).await;
    assert!(res.ok()["pagination"]["count"].as_i64() < Some(all), "districts do not search the country");

    // One row, with its keys in the serializer's order; a missing id.
    let id = seeded(pool, "id", Level::District, "TRUE").await;
    let one = t.get(&format!("{L}/districts/{id}/"), Some(&tok)).await;
    let body = one.ok();
    let want = expected(pool, Level::District, "d.id = ?", "d.id", &[id]).await;
    assert_eq!(body["data"], want);
    assert_eq!(
        keys(&body["data"][0]),
        ["label", "value", "country", "state", "zone", "created_at", "updated_at", "created_by", "updated_by"]
    );
    assert_eq!(
        body["pagination"],
        json!({"count": 1, "totalPages": 1, "isNext": false, "isPrev": false, "nextPage": null})
    );
    let missing = t.get(&format!("{L}/zones/nope/"), Some(&tok)).await;
    assert_eq!(
        missing.ok(),
        &json!({"data": [], "pagination": {"count": 0, "totalPages": 0, "isNext": false, "isPrev": false, "nextPage": null}})
    );
}

/// Every column holding a location id, with or without a foreign key, is
/// counted before a delete (ADR 0023): a later alter cannot bring back the
/// cascade unnoticed.
#[tokio::test]
async fn every_referring_column_is_counted() {
    let Some(t) = TestApp::start().await else { return };
    let named: Vec<(String, String)> = sqlx::query_as(
        "SELECT CAST(table_name AS CHAR), CAST(column_name AS CHAR) FROM information_schema.columns
         WHERE table_schema = DATABASE() AND column_name IN ('country_id', 'state_id', 'zone_id', 'district_id')",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let keyed: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT CAST(table_name AS CHAR), CAST(column_name AS CHAR), CAST(referenced_table_name AS CHAR)
         FROM information_schema.key_column_usage
         WHERE table_schema = DATABASE() AND referenced_table_name IN ('country', 'state', 'zone', 'district')",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert!(!keyed.is_empty() && named.len() >= keyed.len());
    let level_of = |table: &str| Level::ALL.into_iter().find(|l| l.table() == table).unwrap();
    let counted = |level: Level, table: &str, column: &str| {
        level.references().iter().any(|r| r.table == table && r.column == column)
    };
    for (table, column) in &named {
        let level = level_of(column.trim_end_matches("_id"));
        assert!(counted(level, table, column), "{table}.{column} is not counted for {level:?}");
    }
    for (table, column, referenced) in &keyed {
        assert!(counted(level_of(referenced), table, column), "{table}.{column} -> {referenced} is not counted");
    }
    let total: usize = Level::ALL.iter().map(|l| l.references().len()).sum();
    assert_eq!(total, named.len(), "every counted column exists");
}

#[tokio::test]
async fn pairs_django_could_not_serve_answer_405() {
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    for level in Level::ALL {
        let all = format!("{L}/{}/", level.path());
        let one = format!("{L}/{}/some-id/", level.path());
        for (method, path) in [("PATCH", &all), ("DELETE", &all), ("POST", &one), ("PUT", &one)] {
            let res = t.json(method, path, Some(&tok), &json!({})).await;
            assert_eq!(
                (res.status.as_u16(), res.general()),
                (405, Some(format!("Method \"{method}\" not allowed.").as_str())),
                "{method} {path}"
            );
        }
    }
    let res = t.json("POST", &format!("{L}/countries/list/"), Some(&tok), &json!({})).await;
    assert_eq!(res.status.as_u16(), 405);
}
