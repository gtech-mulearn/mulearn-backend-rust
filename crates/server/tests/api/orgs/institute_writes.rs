//! Organisation creates and edits.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{I, affiliation, audits, code, drop_marked, mark, org, place};
use crate::common::{Res, TestApp, admin, someone, token};

/// `(org_type, affiliation_id, district_id)` and the `college` rows of
/// organisation `id`.
async fn stored(pool: &MySqlPool, id: &str) -> ((String, Option<String>, Option<String>), i64) {
    let row = sqlx::query_as("SELECT org_type, affiliation_id, district_id FROM organization WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    let colleges = sqlx::query_scalar("SELECT COUNT(*) FROM college WHERE org_id = ?").bind(id).fetch_one(pool).await;
    (row, colleges.unwrap())
}

/// The id of the organisation titled `title`.
async fn id_of(pool: &MySqlPool, title: &str) -> String {
    sqlx::query_scalar("SELECT id FROM organization WHERE title = ?").bind(title).fetch_one(pool).await.unwrap()
}

/// The webhook messages naming `mark`, in order.
fn hooks(t: &TestApp, mark: &str) -> Vec<String> {
    t.upstream.hooks.lock().unwrap().iter().filter(|h| h.contains(mark)).cloned().collect()
}

/// `general[0]` of a 400, as text (its keys in order).
#[track_caller]
fn general(res: &Res) -> String {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    res.json["message"]["general"][0].to_string()
}

#[tokio::test]
async fn creates_check_every_field_and_store_the_type_canonically() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let p = place(&t.pool, 5).await;
    let aff = affiliation(&t.pool, &format!("{m} aff"), &by).await;
    let path = format!("{I}/create/");
    let body = |title: &str, code: &str, kind: &str| json!({"title": title, "code": code, "org_type": kind, "affiliation": aff, "district": p[0].0});

    let required = r#"["This field is required."]"#;
    assert_eq!(
        general(&t.json("POST", &path, Some(&tok), &json!({})).await),
        format!(r#"{{"title":{required},"code":{required},"org_type":{required},"district":{required}}}"#),
        "Django's field order, errors in general"
    );
    let mut no_affiliation = body(&format!("{m} c"), &code(), "College");
    no_affiliation.as_object_mut().unwrap().remove("affiliation");
    let res = t.json("POST", &path, Some(&tok), &no_affiliation).await;
    assert_eq!(general(&res), r#"{"org_type":["Invalid organization affiliation"]}"#);
    let mut unknown = body(&format!("{m} c"), &code(), "College");
    unknown["affiliation"] = json!("nope");
    unknown["district"] = json!("nope");
    let res = t.json("POST", &path, Some(&tok), &unknown).await;
    assert_eq!(
        general(&res),
        r#"{"org_type":["Invalid organization affiliation"],"affiliation":["Invalid pk \"nope\" - object does not exist."],"district":["Invalid district"]}"#
    );
    let res = t.json("POST", &path, Some(&tok), &body(&format!("{m} u"), &code(), "University")).await;
    assert_eq!(general(&res), r#"{"org_type":["Invalid organization type"]}"#, "W3-ORG-9");
    let res = t.json("POST", &path, Some(&tok), &body(&"x".repeat(101), &"c".repeat(13), "School")).await;
    assert_eq!(
        general(&res),
        r#"{"title":["Ensure this field has no more than 100 characters."],"code":["Ensure this field has no more than 12 characters."]}"#
    );

    let college = code();
    let signup = || t.get("register/colleges/", None);
    assert!(!signup().await.ok().to_string().contains(&m), "the signup list, read before the create");
    let res = t.json("POST", &path, Some(&tok), &body(&format!("  {m} college "), &college, "college")).await;
    assert_eq!(res.ok(), &json!({}), "{}", res.json);
    assert_eq!(res.general(), Some("Organisation added successfully"));
    assert!(signup().await.ok().to_string().contains(&format!("{m} college")), "and read again after it");
    let id = id_of(&t.pool, &format!("{m} college")).await;
    assert_eq!(stored(&t.pool, &id).await, (("College".into(), Some(aff.clone()), Some(p[0].0.clone())), 1));
    let level: i32 =
        sqlx::query_scalar("SELECT level FROM college WHERE org_id = ?").bind(&id).fetch_one(&t.pool).await.unwrap();
    assert_eq!(level, 0, "W3-ORG-9: a College gets its college row");
    assert_eq!(
        audits(&t.pool, "organization", &id).await,
        [(
            "ORG_CREATE".into(),
            by.id.clone(),
            None,
            Value::Null,
            json!({"title": format!("{m} college"), "code": college, "org_type": "College", "affiliation_id": aff,
                   "district_id": p[0].0})
        )]
    );
    let res = t.json("POST", &path, Some(&tok), &body(&format!("{m} again"), &college.to_uppercase(), "School")).await;
    assert_eq!(general(&res), r#"{"code":["organization with this code already exists."]}"#, "codes fold");

    let res = t.json("POST", &path, Some(&tok), &body(&format!("{m} company"), &code(), "COMPANY")).await;
    res.ok();
    let company = id_of(&t.pool, &format!("{m} company")).await;
    assert_eq!(
        stored(&t.pool, &company).await,
        (("Company".into(), None, Some(p[0].0.clone())), 0),
        "only a College keeps an affiliation"
    );
    let res = t.json("POST", &path, Some(&tok), &body(&format!("{m} club"), &code(), "community")).await;
    res.ok();
    t.upstream.wait_for_hook(&format!("community<|=|>create<|=|>{m} club")).await;
    assert_eq!(hooks(&t, &m), [format!("community<|=|>create<|=|>{m} club")], "only a community is announced");

    let res =
        t.json("POST", &path, Some(&token(&someone(&t.pool).await)), &body(&format!("{m} x"), &code(), "School")).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn edits_find_the_code_check_the_body_and_keep_the_college_row_in_step() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let p = place(&t.pool, 6).await;
    let aff = affiliation(&t.pool, &format!("{m} aff"), &by).await;
    // A type stored before Rust checked it (W3-ORG-9).
    let (id, own) = org(&t.pool, &format!("{m} club"), "community", None, &by).await;
    let (_, other) = org(&t.pool, &format!("{m} other"), "School", None, &by).await;
    let path = format!("{I}/edit/{}/", own.to_uppercase());
    let body = |title: &str, kind: &str| json!({"title": format!("{m} {title}"), "code": own, "org_type": kind, "affiliation": aff, "district": p[0].0});

    t.json("PUT", &format!("{I}/edit/{m}/"), Some(&tok), &json!({})).await.assert_bad("Invalid organization code");
    let res = t.json("PUT", &path, Some(&tok), &json!({"code": other})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"]["title"], json!(["This field is required."]), "errors spread into message");
    assert_eq!(res.json["message"]["code"], json!(["organization with this code already exists."]));

    let res = t.json("PUT", &path, Some(&tok), &body("club 2", "Community")).await;
    res.ok();
    assert_eq!(res.general(), Some("Organization edited successfully"));
    assert_eq!(stored(&t.pool, &id).await, (("Community".into(), None, Some(p[0].0.clone())), 0));
    t.upstream.wait_for_hook(&format!("community<|=|>edit<|=|>{m} club 2<|=|>{m} club")).await;
    t.json("PUT", &path, Some(&tok), &body("club 2", "community")).await.ok();
    let res = t.json("PUT", &path, Some(&tok), &body("college", "College")).await;
    res.ok();
    t.upstream.wait_for_hook(&format!("community<|=|>delete<|=|>{m} club 2")).await;
    assert_eq!(
        hooks(&t, &m),
        [format!("community<|=|>edit<|=|>{m} club 2<|=|>{m} club"), format!("community<|=|>delete<|=|>{m} club 2")],
        "nothing for an unchanged edit; one message for a renamed type change (W3-ORG-19)"
    );
    assert_eq!(stored(&t.pool, &id).await, (("College".into(), Some(aff.clone()), Some(p[0].0.clone())), 1));
    t.json("PUT", &path, Some(&tok), &body("college", "College")).await.ok();
    assert_eq!(stored(&t.pool, &id).await.1, 1, "one college row");
    t.json("PUT", &path, Some(&tok), &body("school", "School")).await.ok();
    assert_eq!(
        stored(&t.pool, &id).await,
        (("School".into(), None, Some(p[0].0.clone())), 0),
        "the row goes with the type"
    );

    let trail = audits(&t.pool, "organization", &id).await;
    assert_eq!(trail.len(), 3, "an edit that changes nothing writes no row");
    assert!(trail.iter().all(|r| r.0 == "ORG_UPDATE" && r.1 == by.id));
    let state = |title: &str, kind: &str, affiliation: Option<&str>, district: Option<&str>| {
        json!({"title": format!("{m} {title}"), "code": own, "org_type": kind, "affiliation_id": affiliation,
               "district_id": district})
    };
    let district = Some(p[0].0.as_str());
    for (old, new) in [
        (state("club", "community", None, None), state("club 2", "Community", None, district)),
        (state("club 2", "Community", None, district), state("college", "College", Some(&aff), district)),
        (state("college", "College", Some(&aff), district), state("school", "School", None, district)),
    ] {
        assert!(trail.iter().any(|r| r.3 == old && r.4 == new), "{old} -> {new}: {trail:?}");
    }

    let res = t.json("PUT", &path, Some(&token(&someone(&t.pool).await)), &body("x", "School")).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m, &[]).await;
}
