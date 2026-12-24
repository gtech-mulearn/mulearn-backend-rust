//! `dashboard/campus/ig-chapters/`: who gets in, the methods served (W3-CMP-1), the list with its seats and
//! member counts (W3-CMP-9, W3-CMP-13), the create's field checks and the return of a deleted chapter
//! (owner default B-Q6, W3-CMP-4).

use campus::chapters::form::{ACTIVE_EXISTS, NOT_MEMBER};
use campus::chapters::write::{CREATED, DELETED, NOT_FOUND};
use campus::staff::NO_ORG_HAVE;
use platform::form::{INVALID_URL, REQUIRED, UNKNOWN, no_such_pk};
use platform::permission::role;
use serde_json::{Value, json};

use super::staff_kit::{at, campus, campus_mentor, chapter, group, learn, not_allowed, refused, staff};
use super::{Link, World};
use crate::common::{TestApp, token};

/// The field errors of a 400.
#[track_caller]
fn fields(res: &crate::common::Res) -> &Value {
    assert_eq!(res.status.as_u16(), 400, "{}", res.json);
    &res.json["message"]
}

#[tokio::test]
async fn the_token_comes_first_then_the_role_then_the_college() {
    let Some(t) = TestApp::start().await else { return };
    let item = at("ig-chapters/x/");
    for (method, path) in [
        ("GET", at("ig-chapters/")),
        ("POST", at("ig-chapters/")),
        ("PATCH", item.clone()),
        ("DELETE", item.clone()),
        ("POST", at("ig-chapters/x/join/")),
        ("DELETE", at("ig-chapters/x/leave/")),
    ] {
        let res = t.json(method, &path, None, &json!({})).await;
        assert_eq!(
            (res.status.as_u16(), &res.json),
            (403, &json!({"hasError": true, "message": {"general": ["Invalid token header"]}, "statusCode": 1000})),
            "{method} {path}"
        );
    }
    let mut w = World::new(&t.pool, "cg").await;
    let college = campus(&w, "c", "W3ZDCG").await;
    let plain = token(&w.member("W3ZD Plain", &college).await);
    let (_, enabler) = staff(&mut w, "W3ZD Enabler", &college, role::ENABLER).await;
    let mentor = w.member("W3ZD Mentor", &college).await;
    campus_mentor(&w, &mentor, &college, true).await;
    let lapsed = w.member("W3ZD Lapsed", &college).await;
    campus_mentor(&w, &lapsed, &college, false).await;
    let homeless = w.person("W3ZD Homeless").await;
    w.role(&homeless, role::CAMPUS_LEAD, Link::Held, w.ago(5)).await;
    let homeless = token(&homeless);
    for tok in [&plain, &token(&lapsed)] {
        refused(&t.get(&at("ig-chapters/"), Some(tok)).await);
    }
    for tok in [&plain, &enabler, &token(&mentor)] {
        refused(&t.json("POST", &at("ig-chapters/"), Some(tok), &json!({})).await);
        refused(&t.json("PATCH", &item, Some(tok), &json!({})).await);
        refused(&t.json("DELETE", &item, Some(tok), &json!({})).await);
    }
    for tok in [&enabler, &token(&mentor)] {
        assert_eq!(t.get(&at("ig-chapters/"), Some(tok)).await.ok(), &json!([]));
    }
    t.get(&at("ig-chapters/"), Some(&homeless)).await.assert_bad(NO_ORG_HAVE);
    t.json("POST", &at("ig-chapters/"), Some(&homeless), &json!({})).await.assert_bad(NO_ORG_HAVE);
    w.finish().await;
}

#[tokio::test]
async fn only_the_combinations_django_could_answer_are_served() {
    let Some(t) = TestApp::start().await else { return };
    let (list, item) = (at("ig-chapters/"), at("ig-chapters/x/"));
    for (method, path) in [("GET", &item), ("POST", &item), ("PATCH", &list), ("DELETE", &list), ("PUT", &list)] {
        not_allowed(&t.json(method, path, None, &json!({})).await, method);
    }
    not_allowed(&t.get(&at("ig-chapters/x/join/"), None).await, "GET");
    not_allowed(&t.json("POST", &at("ig-chapters/x/leave/"), None, &json!({})).await, "POST");
}

/// A world with a college, its Campus Lead and two groups.
async fn setup(t: &TestApp, tag: &'static str, code: &str) -> (World, String, String, String, String) {
    let mut w = World::new(&t.pool, tag).await;
    let college = campus(&w, "c", code).await;
    let (lead, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let g1 = group(&w, &lead, "g1", &format!("W3ZD {code} One"), &format!("{code}1"), "active").await;
    let g2 = group(&w, &lead, "g2", &format!("W3ZD {code} Two"), &format!("{code}2"), "active").await;
    (w, college, tok, g1, g2)
}

#[tokio::test]
async fn the_list_shows_the_active_chapters_with_their_seats_and_learners() {
    let Some(t) = TestApp::start().await else { return };
    let (mut w, college, tok, g1, g2) = setup(&t, "cl", "W3ZDCL").await;
    let other = campus(&w, "o", "W3ZDCLO").await;
    let seat = w.member("W3ZD Seated", &college).await;
    let g3 = group(&w, &seat, "g3", "W3ZD W3ZDCL Three", "W3ZDCL3", "active").await;
    let c1 = chapter(&t, &tok, &college, &g1, Some(&seat)).await;
    let c2 = chapter(&t, &tok, &college, &g2, None).await;
    let c3 = chapter(&t, &tok, &college, &g3, None).await;
    let res = t.json("DELETE", &at(&format!("ig-chapters/{c3}/")), Some(&tok), &json!({})).await;
    assert_eq!(res.json["message"]["general"], json!([DELETED]));
    let counted = w.member("W3ZD Counted", &college).await;
    learn(&w, &counted, &g1, "LEARNER", true).await;
    let twice = w.member("W3ZD Twice", &college).await;
    w.link(&twice, &college, true, w.ago(3)).await;
    learn(&w, &twice, &g1, "LEARNER", true).await;
    let pending = w.person("W3ZD Pending").await;
    w.link(&pending, &college, false, w.ago(3)).await;
    let elsewhere = w.member("W3ZD Elsewhere", &other).await;
    let left = w.member("W3ZD Left", &college).await;
    learn(&w, &left, &g1, "LEARNER", false).await;
    let mentor = w.member("W3ZD Mentor", &college).await;
    learn(&w, &mentor, &g1, "MENTOR", true).await;
    let suspended = w.member("W3ZD Suspended", &college).await;
    w.suspend(&suspended).await;
    for f in [&pending, &elsewhere, &suspended] {
        learn(&w, f, &g1, "LEARNER", true).await;
    }
    let res = t.get(&at("ig-chapters/"), Some(&tok)).await;
    let first = json!({
        "id": c1, "ig_id": g1, "ig_name": "W3ZD W3ZDCL One", "ig_code": "W3ZDCL1", "ig_cover_media_id": null,
        "ig_icon_media_id": null, "ig_cover_image": null, "ig_icon_image": null, "lead_id": seat.id,
        "lead_name": "W3ZD Seated", "co_lead_name": null, "description": "Chapter", "icon_link": null,
        "is_active": true, "campus_ig_member_count": 2
    });
    let second = json!({
        "id": c2, "ig_id": g2, "ig_name": "W3ZD W3ZDCL Two", "ig_code": "W3ZDCL2", "ig_cover_media_id": null,
        "ig_icon_media_id": null, "ig_cover_image": null, "ig_icon_image": null, "lead_name": null,
        "co_lead_name": null, "description": "Chapter", "icon_link": null, "is_active": true,
        "campus_ig_member_count": 0
    });
    assert_eq!(res.ok(), &json!([first, second]));
    let keys: Vec<&str> = res.ok()[0].as_object().unwrap().keys().map(String::as_str).collect();
    let order: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, order);
    w.finish().await;
}

#[tokio::test]
async fn a_create_answers_each_field_in_drf_order() {
    let Some(t) = TestApp::start().await else { return };
    let (mut w, college, tok, g1, _) = setup(&t, "cf", "W3ZDCF").await;
    let other = campus(&w, "o", "W3ZDCFO").await;
    let outsider = w.member("W3ZD Outsider", &other).await;
    let alumnus = w.member("W3ZD Alumnus", &college).await;
    sqlx::query("UPDATE user_organization_link SET is_alumni = 1 WHERE user_id = ?")
        .bind(&alumnus.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let gone = w.member("W3ZD Gone", &college).await;
    w.suspend(&gone).await;
    let post = |body: Value| {
        let t = &t;
        let tok = tok.clone();
        async move { t.json("POST", &at("ig-chapters/"), Some(&tok), &body).await }
    };
    assert_eq!(fields(&post(json!({})).await), &json!({"general": [], "ig": [REQUIRED]}));
    assert_eq!(
        fields(&post(json!({"ig": g1, "lead": "x", "extra": 1})).await),
        &json!({"general": [], "extra": [UNKNOWN]})
    );
    assert_eq!(
        fields(&post(json!({"ig": "nope", "icon_link": "ftp://x", "lead": "nobody@mulearn"})).await),
        &json!({"general": [], "ig": [no_such_pk("nope")], "icon_link": [INVALID_URL],
                "lead": ["Object with muid=nobody@mulearn does not exist."]})
    );
    for f in [&outsider, &alumnus, &gone] {
        assert_eq!(
            fields(&post(json!({"ig": g1, "lead": f.muid})).await),
            &json!({"general": [], "lead": [NOT_MEMBER]}),
            "{}",
            f.muid
        );
    }
    let long = format!("https://x.test/{}", "a".repeat(490));
    assert_eq!(
        fields(&post(json!({"ig": g1, "icon_link": long})).await),
        &json!({"general": [], "icon_link": ["Ensure this field has no more than 500 characters."]})
    );
    chapter(&t, &tok, &college, &g1, None).await;
    assert_eq!(fields(&post(json!({"ig": g1})).await), &json!({"general": [], "ig": [ACTIVE_EXISTS]}));
    let res = t.json("PATCH", &at("ig-chapters/nope/"), Some(&tok), &json!({})).await;
    res.assert_bad(NOT_FOUND);
    w.finish().await;
}

#[tokio::test]
async fn a_deleted_chapter_comes_back_with_its_id() {
    let Some(t) = TestApp::start().await else { return };
    let (w, college, tok, g1, _) = setup(&t, "cr", "W3ZDCR").await;
    let id = chapter(&t, &tok, &college, &g1, None).await;
    t.json("DELETE", &at(&format!("ig-chapters/{id}/")), Some(&tok), &json!({})).await.ok();
    let body = json!({"ig": g1, "description": "Again", "icon_link": "https://x.test/i.png"});
    let res = t.json("POST", &at("ig-chapters/"), Some(&tok), &body).await;
    assert_eq!(res.json["message"]["general"], json!([CREATED]), "{}", res.json);
    let rows: Vec<(String, bool, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT id, is_active, description, icon_link FROM campus_ig_chapter WHERE org_id = ?")
            .bind(&college)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(rows, [(id, true, Some("Again".into()), Some("https://x.test/i.png".into()))]);
    w.finish().await;
}
