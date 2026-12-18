//! Location dropdowns and public filter lists.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::TestApp;

async fn pairs(pool: &MySqlPool, sql: &str, key: &str) -> Value {
    let rows: Vec<(String, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned())).fetch_all(pool).await.unwrap();
    Value::Array(rows.into_iter().map(|(id, v)| json!({"id": id, key: v})).collect())
}

#[tokio::test]
async fn dropdowns_list_every_row_by_name_then_id() {
    let Some(t) = TestApp::start().await else { return };
    for (path, table) in [("countries", "country"), ("states", "state"), ("zones", "zone")] {
        let res = t.get(&format!("dashboard/location/{path}/list/"), None).await;
        let want = pairs(&t.pool, &format!("SELECT id, name FROM {table} ORDER BY name, id"), "name").await;
        assert_ne!(want, json!([]), "mu_test has {table} rows");
        assert_eq!(res.ok(), &want, "{path}");
        // Key order is Django's `.values("id", "name")`.
        let body = std::str::from_utf8(&res.bytes).unwrap();
        assert!(body.contains(r#"{"id":"#) && body.contains(r#"","name":"#), "{body}");
    }
    // A token is not needed and a bad one is not looked at.
    let res = t.get("dashboard/location/zones/list/", Some("not-a-token")).await;
    res.ok();
}

#[tokio::test]
async fn public_filter_lists_follow_their_parent() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let countries = pairs(pool, "SELECT id, name FROM country ORDER BY name, id", "name").await;
    assert_eq!(t.get("public/list/country/", None).await.ok(), &json!({"countries": countries}));

    let (country,): (String,) =
        sqlx::query_as("SELECT country_id FROM state ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let states =
        pairs(pool, &format!("SELECT id, name FROM state WHERE country_id = '{country}' ORDER BY name, id"), "name")
            .await;
    assert_eq!(t.get(&format!("public/list/state/?country_id={country}"), None).await.ok(), &json!({"states": states}));

    let (state,): (String,) =
        sqlx::query_as("SELECT state_id FROM zone ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let districts = pairs(
        pool,
        &format!(
            "SELECT d.id, d.name FROM district d JOIN zone z ON z.id = d.zone_id WHERE z.state_id = '{state}' ORDER BY d.name, d.id"
        ),
        "name",
    )
    .await;
    assert_ne!(districts, json!([]));
    assert_eq!(
        t.get(&format!("public/list/district/?state_id={state}"), None).await.ok(),
        &json!({"districts": districts})
    );

    let (district,): (String,) =
        sqlx::query_as("SELECT district_id FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1")
            .fetch_one(pool)
            .await
            .unwrap();
    let colleges = pairs(
        pool,
        &format!("SELECT id, title FROM organization WHERE org_type = 'College' AND district_id = '{district}' ORDER BY title, id"),
        "title",
    )
    .await;
    let departments = pairs(pool, "SELECT id, title FROM department ORDER BY title, id", "title").await;
    let res = t.get(&format!("public/list/college/?district_id={district}"), None).await;
    assert_eq!(res.ok(), &json!({"colleges": colleges, "departments": departments}));

    // A missing parent id matches nothing (Django's `filter(x=None)`); departments are still listed.
    assert_eq!(t.get("public/list/state/", None).await.ok(), &json!({"states": []}));
    assert_eq!(t.get("public/list/district/", None).await.ok(), &json!({"districts": []}));
    assert_eq!(t.get("public/list/college/", None).await.ok()["departments"], departments);
    assert_eq!(t.get("public/list/state/?country_id=", None).await.ok(), &json!({"states": []}));
    // The last value of a repeated parameter wins, as QueryDict.get.
    let res = t.get(&format!("public/list/state/?country_id=nope&country_id={country}"), None).await;
    assert_eq!(res.ok(), &json!({"states": states}));
}

#[tokio::test]
async fn list_routes_refuse_other_methods() {
    let Some(t) = TestApp::start().await else { return };
    let res = t.json("POST", "public/list/country/", None, &json!({})).await;
    assert_eq!((res.status.as_u16(), res.general()), (405, Some("Method \"POST\" not allowed.")));
}
