//! `dashboard/campus/social-links/`, `social-links/<link_id>/` (one row per platform, W3-CMP-16; the methods
//! Django answered with a 500 are 405, W3-CMP-1) and `showcase/` (links and emails checked, errors in
//! `message`, W3-CMP-15).

use campus::social::showcase::{INVALID_EMAIL, NOT_FOUND as NO_SHOWCASE, UPDATED};
use campus::social::{DELETED, NOT_FOUND, SAVED, bad_platform};
use campus::staff::NO_ORG_HAVE;
use platform::db::NO_USER;
use platform::form::{INVALID_URL, NULL, REQUIRED, UNKNOWN};
use platform::permission::role;
use serde_json::{Value, json};

use super::World;
use super::staff_kit::{at, campus, not_allowed, refused, staff};
use crate::common::{TestApp, json_request, token};

/// The college's links: platform and url.
async fn links(t: &TestApp, org: &str) -> Vec<(String, String, String)> {
    sqlx::query_as("SELECT id, platform, url FROM campus_social_link WHERE org_id = ? ORDER BY platform")
        .bind(org)
        .fetch_all(&t.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_link_is_saved_once_per_platform_and_deleted_by_id() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "so").await;
    let college = campus(&w, "c", "W3ZDSO").await;
    let other = campus(&w, "o", "W3ZDSOO").await;
    let (_, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let (_, theirs) = staff(&mut w, "W3ZD Their Lead", &other, role::LEAD_ENABLER).await;
    let put = async |tok: &str, body: Value| t.json("PUT", &at("social-links/"), Some(tok), &body).await;
    let saved = put(&tok, json!({"platform": "github", "url": "https://github.com/a"})).await;
    assert_eq!(saved.json["message"]["general"], json!([SAVED]), "{}", saved.json);
    put(&tok, json!({"platform": " github ", "url": "https://github.com/b"})).await.ok();
    put(&tok, json!({"platform": "website", "url": "http://w3zd.test"})).await.ok();
    put(&theirs, json!({"platform": "github", "url": "https://github.com/theirs"})).await.ok();
    let mine = links(&t, &college).await;
    let shape: Vec<(&str, &str)> = mine.iter().map(|(_, p, u)| (p.as_str(), u.as_str())).collect();
    assert_eq!(shape, [("github", "https://github.com/b"), ("website", "http://w3zd.test")]);
    for (body, errors) in [
        (json!({}), json!({"general": [], "platform": [REQUIRED], "url": [REQUIRED]})),
        (
            json!({"platform": "GitHub", "url": "javascript:alert(1)"}),
            json!({"general": [], "platform": [bad_platform()], "url": [INVALID_URL]}),
        ),
        (json!({"platform": "github", "url": null, "id": 1}), json!({"general": [], "id": [UNKNOWN]})),
        (json!({"platform": "github", "url": ""}), json!({"general": [], "url": ["This field may not be blank."]})),
    ] {
        let res = put(&tok, body.clone()).await;
        assert_eq!((res.status.as_u16(), &res.json["message"]), (400, &errors), "{body}");
    }
    let (their_id, _, _) = links(&t, &other).await.remove(0);
    let delete = async |id: &str| t.json("DELETE", &at(&format!("social-links/{id}/")), Some(&tok), &json!({})).await;
    delete(&their_id).await.assert_bad(NOT_FOUND);
    assert_eq!(delete(&mine[0].0).await.json["message"]["general"], json!([DELETED]));
    delete(&mine[0].0).await.assert_bad(NOT_FOUND);
    assert_eq!(links(&t, &college).await.len(), 1);
    assert_eq!(links(&t, &other).await.len(), 1);
    w.finish().await;
}

#[tokio::test]
async fn the_social_and_showcase_routes_check_the_role_and_the_methods() {
    let Some(t) = TestApp::start().await else { return };
    not_allowed(&t.json("DELETE", &at("social-links/"), None, &json!({})).await, "DELETE");
    not_allowed(&t.json("PUT", &at("social-links/x/"), None, &json!({})).await, "PUT");
    not_allowed(&t.get(&at("social-links/"), None).await, "GET");
    not_allowed(&t.json("PUT", &at("showcase/"), None, &json!({})).await, "PUT");
    let mut w = World::new(&t.pool, "sr").await;
    let college = campus(&w, "c", "W3ZDSR").await;
    let (_, enabler) = staff(&mut w, "W3ZD Enabler", &college, role::ENABLER).await;
    let plain = token(&w.member("W3ZD Plain", &college).await);
    let homeless = w.person("W3ZD Homeless").await;
    w.role(&homeless, role::CAMPUS_LEAD, super::Link::Held, w.ago(5)).await;
    let homeless = token(&homeless);
    for tok in [&enabler, &plain] {
        refused(&t.json("PUT", &at("social-links/"), Some(tok), &json!({})).await);
        refused(&t.json("DELETE", &at("social-links/x/"), Some(tok), &json!({})).await);
        refused(&t.json("PATCH", &at("showcase/"), Some(tok), &json!({})).await);
    }
    refused(&t.get(&at("showcase/"), Some(&plain)).await);
    t.get(&at("showcase/"), Some(&enabler)).await.assert_bad(NO_SHOWCASE);
    for (method, path) in
        [("PUT", "social-links/"), ("DELETE", "social-links/x/"), ("PATCH", "showcase/"), ("GET", "showcase/")]
    {
        t.json(method, &at(path), Some(&homeless), &json!({})).await.assert_bad(NO_ORG_HAVE);
    }
    w.finish().await;
}

#[tokio::test]
async fn a_showcase_is_made_by_its_first_patch_and_changed_field_by_field() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "sc").await;
    let college = campus(&w, "c", "W3ZDSC").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let patch = async |body: Value| t.json("PATCH", &at("showcase/"), Some(&tok), &body).await;
    let res = patch(json!({"about": " Our campus ", "org_id": "ignored", "updated_at": "ignored"})).await;
    assert_eq!(res.json["message"]["general"], json!([UPDATED]), "{}", res.json);
    let read = t.get(&at("showcase/"), Some(&tok)).await;
    let stamp = read.ok()["updated_at"].clone();
    assert_eq!(
        read.ok(),
        &json!({"org_id": college, "about": "Our campus", "hero_image": null, "highlights": [], "gallery": [],
                "testimonials": [], "contact_email": null, "contact_phone": null, "updated_at": stamp})
    );
    patch(json!({"gallery": [{"url": "https://x.test/1.png"}], "contact_email": "campus@w3zd.test", "hero_image": ""}))
        .await
        .ok();
    let read = t.get(&at("showcase/"), Some(&tok)).await;
    assert_eq!(
        (&read.ok()["about"], &read.ok()["gallery"], &read.ok()["contact_email"], &read.ok()["hero_image"]),
        (&json!("Our campus"), &json!([{"url": "https://x.test/1.png"}]), &json!("campus@w3zd.test"), &json!(""))
    );
    let res =
        patch(json!({"hero_image": "javascript:x", "highlights": null, "contact_email": "nobody", "about": null}))
            .await;
    assert_eq!(
        (res.status.as_u16(), &res.json["message"]),
        (
            400,
            &json!({"general": [], "hero_image": [INVALID_URL], "highlights": [NULL], "contact_email": [INVALID_EMAIL]})
        )
    );
    let res = patch(json!({"motto": "x"})).await;
    assert_eq!(res.json["message"], json!({"general": [], "motto": [UNKNOWN]}));
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM college_showcase WHERE org_id = ? AND updated_by = ?")
        .bind(&college)
        .bind(&cl.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    let res = t
        .behind_user_lock(&cl.id, true, json_request("PATCH", &at("showcase/"), Some(&tok), &json!({"about": "x"})))
        .await;
    res.assert_bad(NO_USER);
    let res = t.behind_user_lock(
        &cl.id,
        true,
        json_request("PUT", &at("social-links/"), Some(&tok), &json!({"platform": "other", "url": "https://x.test"})),
    );
    res.await.assert_bad(NO_USER);
    w.finish().await;
}
