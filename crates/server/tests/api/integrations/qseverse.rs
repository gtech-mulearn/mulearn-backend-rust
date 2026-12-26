//! QSeverse's routes against a fake, and the retired Wadhwani paths.

use integrations::qseverse::PARTNER_ERROR;
use integrations::qseverse::issue::{NOT_CONNECTED, NOT_HELD};
use integrations::qseverse::reads::{MISSING, NOT_YOURS};
use platform::permission::PERMISSION_REQUIRED_MESSAGE;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::fake::FakeQs;
use super::{QS_KEY, app, email};
use crate::common::{Fixture, PLAIN, Res, TestApp, adding_accounts, admin, drop_account, pick, throwaway, token};

const ISSUE: &str = "integrations/qseverse/issue-vc/";

/// A `has_vc` (or not) achievement held by `user`, created by them so it
/// goes with their account: its template id and name.
async fn held(pool: &MySqlPool, user: &Fixture, has_vc: bool) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let (template, name) = (format!("tpl-{}", &id[..8]), format!("RS VC {}", &id[..8]));
    sqlx::query(
        "INSERT INTO achievement (id, name, description, icon, has_vc, tags, type, template_id, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, '', '', ?, '[]', 'badge', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(&name)
    .bind(has_vc)
    .bind(&template)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_achievements_log (id, user_id, achievement_id, is_issued, vc_url, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), ?, ?, 1, '', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(&id)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    (template, name)
}

async fn issue(t: &TestApp, tok: &str, body: Value) -> Res {
    t.json("POST", ISSUE, Some(tok), &body).await
}

/// Asserts a 400 whose `response` is `response`.
#[track_caller]
fn refused(res: &Res, response: &Value) {
    assert_eq!(res.status, 400, "{}", res.json);
    assert_eq!(res.response(), response);
}

fn issue_body(did: &str, template: &str, kind: &str) -> Value {
    json!({
        "subject_info": {"type": kind, "did": did, "full_name": "Mallory", "email": "mallory@example.com", "phone": "123"},
        "credential_info": {"name": "Anything", "description": "made up"},
        "template_id": template,
    })
}

#[tokio::test]
async fn issue_builds_the_credential_from_the_callers_achievement() {
    let qs = FakeQs::start().await;
    let Some(t) = app(Some(&qs.url)).await else { return };
    let _accounts = adding_accounts().await;
    let u = throwaway(&t.pool, "qs-issue").await;
    let tok = token(&u);
    let (template, name) = held(&t.pool, &u, true).await;
    let (other_template, _) = held(&t.pool, &u, false).await;
    let did = format!("did:test:{}:2", u.muid);
    let res = issue(&t, &tok, issue_body(&did, &template, "Badge")).await;
    assert_eq!(res.ok(), &json!([{"subject_info": {"s3_url": "https://qs.test/vc.png"}, "message": "qr"}]));
    let calls = qs.calls();
    assert_eq!(calls[0].path, format!("/api/app/connected-users/search?key=muid&value={}", u.muid.replace('@', "%40")));
    let issued = calls.iter().find(|c| c.path == "/api/issue_vc_app").unwrap();
    let sent: Value = serde_json::from_str(&issued.body).unwrap();
    assert_eq!(
        sent,
        json!({
            "api_key": QS_KEY,
            "subject_info": {"type": "Badge", "did": did, "full_name": "Throwaway", "email": email(&t.pool, &u).await},
            "credential_info": {"name": name, "description": ""},
            "template_id": template,
            "send_email": true,
        })
    );
    assert_eq!(issued.auth.as_deref(), Some(format!("ApiKey {QS_KEY}").as_str()));

    let held_by_none = json!({"template_id": [NOT_HELD]});
    refused(&issue(&t, &tok, issue_body(&did, &other_template, "Badge")).await, &held_by_none);
    refused(&issue(&t, &tok, issue_body(&did, "tpl-nobody", "Certificate")).await, &held_by_none);
    let elsewhere = issue_body("did:test:someone-else", &template, "Recognition");
    refused(&issue(&t, &tok, elsewhere).await, &json!({"subject_info": {"did": [NOT_CONNECTED]}}));
    let medal = json!({"subject_info": {"type": ["\"Medal\" is not a valid choice."]}});
    refused(&issue(&t, &tok, issue_body(&did, &template, "Medal")).await, &medal);
    let blank = json!({"subject_info": {"did": did}, "template_id": " "});
    let errors =
        json!({"subject_info": {"type": ["This field is required."]}, "template_id": ["This field may not be blank."]});
    refused(&issue(&t, &tok, blank).await, &errors);
    let extra = json!({"subject_info": "x", "template_id": template, "extra": 1});
    refused(&issue(&t, &tok, extra).await, &json!({"extra": ["Unknown field."]}));
    assert_eq!(t.json("POST", ISSUE, None, &issue_body(&did, &template, "Badge")).await.status, 403);
    qs.go_down();
    refused(&issue(&t, &tok, issue_body(&did, &template, "Badge")).await, &json!({"error": PARTNER_ERROR}));
    assert_eq!(qs.calls().iter().filter(|c| c.path == "/api/issue_vc_app").count(), 1, "nothing refused was issued");
    drop_account(&t.pool, &u).await;
}

#[tokio::test]
async fn search_answers_only_the_callers_own_dids() {
    let qs = FakeQs::start().await;
    let Some(t) = app(Some(&format!("{}/", qs.url))).await else { return };
    let u = pick(&t.pool, PLAIN, 61).await;
    let tok = token(&u);
    let own = format!("integrations/qseverse/connected-users/search?key=muid&value={}", u.muid);
    let res = t.get(&own, Some(&tok)).await;
    assert_eq!(res.ok(), &json!({"dids": [format!("did:test:{}:1", u.muid), format!("did:test:{}:2", u.muid)]}));
    let other = pick(&t.pool, PLAIN, 62).await;
    for query in [
        format!("key=muid&value={}", other.muid),
        format!("key=email&value={}", u.muid),
        format!("key=muid&value={}", u.muid.to_uppercase()),
    ] {
        let res = t.get(&format!("integrations/qseverse/connected-users/search?{query}"), Some(&tok)).await;
        assert_eq!((res.status.as_u16(), res.general()), (403, Some(NOT_YOURS)), "{query}");
    }
    let missing = t.get("integrations/qseverse/connected-users/search?key=muid", Some(&tok)).await;
    assert_eq!((missing.status.as_u16(), missing.response()), (400, &json!({"error": MISSING})));
    assert_eq!(t.get(&own, None).await.status, 403, "a login is required");
    assert_eq!(qs.calls().len(), 1, "only the caller's own search reached QSeverse");
}

#[tokio::test]
async fn the_lists_need_achievement_manage_and_templates_are_cached() {
    let qs = FakeQs::start().await;
    let Some(t) = app(Some(&qs.url)).await else { return };
    let plain = token(&pick(&t.pool, PLAIN, 63).await);
    let boss = token(&admin(&t.pool).await);
    for path in ["integrations/qseverse/connected-users/", "integrations/qseverse/qs-credentials/"] {
        let res = t.get(path, Some(&plain)).await;
        assert_eq!((res.status.as_u16(), res.general()), (403, Some(PERMISSION_REQUIRED_MESSAGE)), "{path}");
        assert_eq!(t.get(path, None).await.status, 403);
    }
    let users = t.get("integrations/qseverse/connected-users/", Some(&boss)).await;
    assert_eq!(users.ok()[0]["did"], "did:test:all");
    for _ in 0..3 {
        let templates = t.get("integrations/qseverse/qs-credentials/", Some(&boss)).await;
        assert_eq!(templates.ok()["read"], 1, "one fetch, then the kept copy");
    }
    assert_eq!(qs.template_reads(), 1);
}

#[tokio::test]
async fn without_settings_every_call_is_a_partner_error() {
    let Some(t) = app(None).await else { return };
    let boss = token(&admin(&t.pool).await);
    for path in ["integrations/qseverse/connected-users/", "integrations/qseverse/qs-credentials/"] {
        let res = t.get(path, Some(&boss)).await;
        assert_eq!((res.status.as_u16(), res.response()), (400, &json!({"error": PARTNER_ERROR})), "{path}");
    }
    let again = t.get("integrations/qseverse/qs-credentials/", Some(&boss)).await;
    assert_eq!(again.response(), &json!({"error": PARTNER_ERROR}), "a failure is not kept");
}

#[tokio::test]
async fn wadhwani_answers_the_json_404() {
    let Some(t) = app(None).await else { return };
    for method in ["GET", "POST"] {
        let res = t.json(method, "integrations/wadhwani/auth-token/", None, &json!({})).await;
        assert_eq!(res.status, 404, "{method}");
        assert_eq!(res.json["message"]["general"], json!(["Not found"]));
    }
}
