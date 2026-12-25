//! The signup form's reference lists and place search (`register/…`).
//!
//! Other suites write organisations, groups and locations meanwhile, so
//! each list is compared as it settles.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::R;
use crate::common::{Res, TestApp, admin, pairs, settled};
use crate::groups;

/// `message.general[0]` of a 400.
fn general_errors(res: &Res) -> &Value {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    &res.json["message"]["general"][0]
}

/// Marks the inactive group the interest list must leave out.
const INACTIVE: &str = "W2R inactive";

#[tokio::test]
async fn fixed_lists_show_every_row_by_label_then_id() {
    let Some(t) = TestApp::start().await else { return };
    // The group tests count every group: they wait while this one exists.
    let _groups = groups::serial().await;
    groups::drop_igs(&t.pool, INACTIVE).await; // left by a failed run
    let by = admin(&t.pool).await.id;
    let hidden = groups::insert_ig(&t.pool, INACTIVE, "W2RINACT", "inactive", &by, &json!([])).await;
    let org = |kind: &str| format!("SELECT id, title FROM organization WHERE org_type = '{kind}' ORDER BY title, id");
    for (path, wrap, key, sql) in [
        ("role/list/", "roles", "title", "SELECT id, title FROM role ORDER BY title, id".to_owned()),
        ("colleges/", "colleges", "title", org("College")),
        // The dashboard sends a search the list ignores (W2-REG-20).
        (
            "department/list/?search=x&perPage=20",
            "departments",
            "title",
            "SELECT id, title FROM department ORDER BY title, id".into(),
        ),
        ("company/list/", "companies", "title", org("Company")),
        ("country/list/", "countries", "name", "SELECT id, name FROM country ORDER BY name, id".into()),
        ("community/list/", "communities", "title", org("Community")),
        (
            "area-of-interest/list/",
            "aois",
            "name",
            "SELECT id, name FROM interest_group WHERE status = 'active' ORDER BY name, id".into(),
        ),
    ] {
        let ((), got) = settled(
            || async { json!({ wrap: pairs(&t.pool, &sql, key).await }) },
            // A bad token is not looked at.
            || async { ((), t.get(&format!("{R}/{path}"), Some("not-a-token")).await.ok().clone()) },
        )
        .await;
        assert_ne!(got[wrap], json!([]), "{path}: the seed has rows");
        assert!(!got.to_string().contains(&hidden), "{path}: an inactive group is not offered");
    }
    groups::drop_igs(&t.pool, INACTIVE).await;
    let res = t.json("POST", &format!("{R}/role/list/"), None, &json!({})).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
}

/// The first value of `sql`, a seeded id.
async fn one(t: &TestApp, sql: &str) -> String {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).fetch_one(&t.pool).await.unwrap()
}

#[tokio::test]
async fn posted_lists_follow_their_parent() {
    let Some(t) = TestApp::start().await else { return };
    let country = one(&t, "SELECT country_id FROM state WHERE name NOT LIKE 'w1-%' ORDER BY id LIMIT 1").await;
    let state =
        one(&t, "SELECT z.state_id FROM district d JOIN zone z ON z.id = d.zone_id ORDER BY d.id LIMIT 1").await;
    let district = one(&t, "SELECT district_id FROM organization WHERE org_type = 'School' ORDER BY id LIMIT 1").await;
    let cases = [
        (
            "state/list/",
            "states",
            "country",
            &country,
            "name",
            format!("SELECT id, name FROM state WHERE country_id = '{country}' ORDER BY name, id"),
        ),
        (
            "district/list/",
            "districts",
            "state",
            &state,
            "name",
            format!(
                "SELECT d.id, d.name FROM district d JOIN zone z ON z.id = d.zone_id WHERE z.state_id = '{state}'
                  ORDER BY d.name, d.id"
            ),
        ),
        (
            "schools/list/",
            "schools",
            "district",
            &district,
            "title",
            format!(
                "SELECT id, title FROM organization WHERE org_type = 'School' AND district_id = '{district}' ORDER BY title, id"
            ),
        ),
    ];
    for (path, wrap, field, id, key, sql) in cases {
        let path = format!("{R}/{path}");
        let ((), got) = settled(
            || async { json!({ wrap: pairs(&t.pool, &sql, key).await }) },
            || async { ((), t.json("POST", &path, None, &json!({ field: id })).await.ok().clone()) },
        )
        .await;
        assert_ne!(got[wrap], json!([]), "{path}: the seed has rows");
        let form = t.form("POST", &path, None, &format!("{field}={id}")).await;
        assert_eq!(form.ok(), &got, "{path}: a form body reads alike");
        // No parent is Django's `filter(x=None)`: the rows without one.
        let orphans = sql.replace(&format!("= '{id}'"), "IS NULL");
        for body in [json!({}), json!({ field: null })] {
            let ((), _) = settled(
                || async { json!({ wrap: pairs(&t.pool, &orphans, key).await }) },
                || async { ((), t.json("POST", &path, None, &body).await.ok().clone()) },
            )
            .await;
        }
        assert_eq!(t.json("POST", &path, None, &json!({ field: 7 })).await.ok(), &json!({ wrap: [] }));
        // W2-REG-16: Django answered a list body with a 500.
        let res = t.json("POST", &path, None, &json!([id])).await;
        assert_eq!(
            general_errors(&res),
            &json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]})
        );
    }
}

#[tokio::test]
async fn the_college_list_caps_searches_and_district_browses() {
    let Some(t) = TestApp::start().await else { return };
    let path = format!("{R}/college/list/");
    let district = one(
        &t,
        "SELECT district_id FROM organization WHERE org_type = 'College' AND district_id IS NOT NULL
          GROUP BY district_id ORDER BY COUNT(*) DESC, district_id LIMIT 1",
    )
    .await;
    let colleges = |extra: &str, limit: u32| {
        format!(
            "SELECT id, title FROM organization WHERE org_type = 'College' {extra} ORDER BY title, id LIMIT {limit}"
        )
    };
    let departments = "SELECT id, title FROM department ORDER BY title, id";
    for (body, sql) in [
        (json!({"district": district}), colleges(&format!("AND district_id = '{district}'"), 500)),
        (
            json!({"district": district, "search": " a "}),
            colleges(&format!("AND district_id = '{district}' AND title LIKE '%a%'"), 20),
        ),
        (json!({}), colleges("", 20)),
        (json!({"district": "", "search": ""}), colleges("", 20)),
    ] {
        let ((), got) = settled(
            || async {
                json!({"colleges": pairs(&t.pool, &sql, "title").await, "departments": pairs(&t.pool, departments, "title").await})
            },
            || async { ((), t.json("POST", &path, None, &body).await.ok().clone()) },
        )
        .await;
        assert!(got["colleges"].as_array().unwrap().len() <= 500, "{body}");
    }
    // W2-REG-15: Django's `.strip()` on a list was a 500.
    let res = t.json("POST", &path, None, &json!({"search": ["x"]})).await;
    assert_eq!(general_errors(&res), &json!({"search": ["Not a valid string."]}));
}

#[tokio::test]
async fn the_place_search_drops_empty_terms_and_orders_by_name() {
    let Some(t) = TestApp::start().await else { return };
    let path = |q: &str| format!("{R}/location/?q={q}");
    for q in ["", "%20,%20,", ","] {
        t.get(&path(q), None).await.assert_bad(accounts::location::REQUIRED);
    }
    t.get(&format!("{R}/location/"), None).await.assert_bad(accounts::location::REQUIRED);
    let got = search(&t, &["District 1", "nowhere"], &path("District%201,,%20nowhere%20")).await;
    assert_eq!(got.as_array().unwrap().len(), 7, "the seed has more than seven districts named District 1…");
    // A state's name finds its districts, though none is named for it.
    let got = search(&t, &["Kerala"], &path("Kerala")).await;
    let got = got.as_array().unwrap();
    assert!(!got.is_empty() && !got.iter().any(|p| p["location"].as_str().unwrap().starts_with("Kerala")));
}

/// The answer to `path` once it settles on [`places`] of `terms`.
async fn search(t: &TestApp, terms: &[&str], path: &str) -> Value {
    let ((), got) = settled(|| places(t, terms), || async { ((), t.get(path, None).await.ok().clone()) }).await;
    got
}

/// The first seven districts, by name, whose name or whose state's or
/// country's contains any of `terms`, as the place search shows them.
async fn places(t: &TestApp, terms: &[&str]) -> Value {
    let any = |term: &str| format!("d.name LIKE '%{term}%' OR s.name LIKE '%{term}%' OR c.name LIKE '%{term}%'");
    let sql = format!(
        "SELECT d.id, d.name, s.name, c.name FROM district d JOIN zone z ON z.id = d.zone_id
           JOIN state s ON s.id = z.state_id JOIN country c ON c.id = s.country_id
          WHERE {} ORDER BY d.name, d.id LIMIT 7",
        terms.iter().map(|t| any(t)).collect::<Vec<_>>().join(" OR ")
    );
    let rows: Vec<(String, String, String, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&t.pool).await.unwrap();
    rows.into_iter().map(|(id, d, s, c)| json!({"id": id, "location": format!("{d}, {s}, {c}")})).collect()
}

#[tokio::test]
async fn the_place_search_is_limited_per_client() {
    let Some(t) = TestApp::start().await else { return };
    let path = format!("{R}/location/?q=District%202");
    let rate = accounts::location::RATE;
    // The limiter refills continuously (one search a second at 60/min), so a
    // slow machine earns back a few while the burst is sent: allow for them.
    let start = std::time::Instant::now();
    let mut served = 0;
    while t.get(&path, None).await.status != StatusCode::TOO_MANY_REQUESTS {
        served += 1;
        assert!(served <= rate.limit * 2, "never throttled after {served} searches");
    }
    let refilled = (start.elapsed().as_secs_f64() * f64::from(rate.limit) / rate.period.as_secs_f64()).ceil();
    assert!(served >= rate.limit, "throttled after only {served} searches");
    assert!(f64::from(served) <= f64::from(rate.limit) + refilled, "{served} served, {refilled} refilled");
}
