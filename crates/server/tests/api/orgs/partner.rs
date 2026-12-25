//! The partner lists under `protected/organisation/`: the institution list
//! behind `ORG_PARTNER_API_KEY` alone (W3-ORG-22), and the public list of a
//! district's Schools and Colleges; both find the district by name
//! (W3-ORG-20).

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{affiliation, drop_marked, kind_of, mark, org, place};
use crate::common::{PROTECTION_KEY, Pending, Res, TestApp, admin, request};

const P: &str = "/api/v1/protected/organisation";
const KEY: &str = "test-partner-key";

async fn listed(t: &TestApp, path: &str, key: Option<&str>) -> Res {
    let mut req = request("GET", path, None);
    if let Some(key) = key {
        req = req.header("protectionKey", key);
    }
    t.call(req.body(Body::empty()).unwrap()).await
}

/// A district name as a path segment.
fn in_path(name: &str) -> String {
    name.replace(' ', "%20")
}

#[track_caller]
fn refused(res: &Res) {
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(
        res.json,
        json!({"hasError": true, "statusCode": 403, "message": {"general": ["Invalid Key"]}, "response": {}})
    );
}

#[tokio::test]
async fn the_institution_list_takes_the_partner_key_and_no_other() {
    let Some(unset) = TestApp::start().await else { return };
    let Some(pending) = Pending::new(&[("ORG_PARTNER_API_KEY", KEY)]).await else { return };
    let t = pending.start().await;
    let by = admin(&t.pool).await;
    let m = mark();
    let kind = kind_of(&m);
    let [(district, district_name), (_, zone), (_, state), (_, country)] = place(&t.pool, 0).await;
    let [(other, _), ..] = place(&t.pool, 1).await;
    let aff = affiliation(&t.pool, &format!("{m} aff"), &by).await;
    let (a, a_code) = org(&t.pool, &format!("{m} a"), &kind, Some(&district), &by).await;
    let (b, b_code) = org(&t.pool, &format!("{m} b"), &kind, Some(&district), &by).await;
    sqlx::query("UPDATE organization SET affiliation_id = ? WHERE id = ?")
        .bind(&aff)
        .bind(&b)
        .execute(&t.pool)
        .await
        .unwrap();
    org(&t.pool, &format!("{m} far"), &kind, Some(&other), &by).await;
    org(&t.pool, &format!("{m} nowhere"), &kind, None, &by).await;
    org(&t.pool, &format!("{m} school"), "School", Some(&district), &by).await;

    let path = format!("{P}/institutes/{}/{}/", kind.to_uppercase(), in_path(&district_name.to_lowercase()));
    for key in [None, Some(PROTECTION_KEY), Some(KEY)] {
        refused(&listed(&unset, &path, key).await);
    }
    for key in [None, Some(""), Some(PROTECTION_KEY), Some("test-partner-ke"), Some("test-partner-key ")] {
        refused(&listed(&t, &path, key).await);
    }
    let res = listed(&t, &path, Some(KEY)).await;
    let chain = json!({"name": district_name, "zone": {"name": zone, "state": {"name": state, "country": country}}});
    let one = |id: &str, title: String, code: &str, affiliation: Value| json!({"id": id, "title": title, "code": code, "affiliation": affiliation, "district": chain});
    let mut want = vec![
        (a.clone(), one(&a, format!("{m} a"), &a_code, Value::Null)),
        (b.clone(), one(&b, format!("{m} b"), &b_code, json!(format!("{m} aff")))),
    ];
    want.sort_by(|x, y| x.0.cmp(&y.0));
    let want: Vec<Value> = want.into_iter().map(|(_, v)| v).collect();
    assert_eq!(res.ok(), &json!({"institutions": want}), "one type, one district, by id");
    let res = listed(&t, &format!("{P}/institutes/{kind}/{m}-nowhere/"), Some(KEY)).await;
    assert_eq!(res.ok(), &json!({"institutions": []}), "an unknown district lists nothing (W3-ORG-20)");
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn the_public_list_holds_a_districts_schools_and_colleges() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let m = mark();
    let [(district, district_name), ..] = place(&t.pool, 2).await;
    let (s, _) = org(&t.pool, &format!("{m} school"), "School", Some(&district), &by).await;
    let (c, _) = org(&t.pool, &format!("{m} college"), "college", Some(&district), &by).await;
    org(&t.pool, &format!("{m} company"), "Company", Some(&district), &by).await;
    org(&t.pool, &format!("{m} nowhere"), "School", None, &by).await;
    let res = listed(&t, &format!("{P}/get-institutes/{}/", in_path(&district_name.to_uppercase())), None).await;
    let all = res.ok().as_array().unwrap().clone();
    let ids: Vec<&str> = all.iter().map(|o| o["id"].as_str().unwrap()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted, "by id");
    let ours: Vec<Value> = all.into_iter().filter(|o| o["title"].as_str().unwrap().starts_with(&m)).collect();
    let mut want = vec![
        json!({"id": s, "title": format!("{m} school"), "district": district_name}),
        json!({"id": c, "title": format!("{m} college"), "district": district_name}),
    ];
    want.sort_by(|x, y| x["id"].as_str().cmp(&y["id"].as_str()));
    assert_eq!(ours, want, "no Company, no organisation of another district");
    let res = listed(&t, &format!("{P}/get-institutes/{m}-nowhere/"), None).await;
    assert_eq!(res.ok(), &json!([]), "an unknown district lists nothing (W3-ORG-20)");
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn the_public_list_is_limited_per_client() {
    let Some(t) = TestApp::start().await else { return };
    let from = |ip: &str| {
        let path = format!("{P}/get-institutes/W3A-nowhere/");
        request("GET", &path, None).header("x-forwarded-for", ip).body(Body::empty()).unwrap()
    };
    let rate = 600;
    let mut passed = 0;
    while t.call(from("198.51.100.41")).await.status == StatusCode::OK {
        passed += 1;
        assert!(passed < rate * 3 / 2, "W3-ORG-24: no limit after {passed}");
    }
    assert!(passed >= rate, "only {passed} passed");
    assert_eq!(t.call(from("198.51.100.42")).await.status, StatusCode::OK, "per client");
}
