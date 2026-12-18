//! The optional-login extractors on probe routes, against the real database
//! (the account-state check reads it).

use axum::Router;
use axum::body::Body;
use axum::routing::get;
use platform::auth::{MaybeUser, MaybeUserStrict};
use platform::envelope::ok;
use serde_json::{Value, json};

use crate::common::{PUBLIC, Pending, Res, TestApp, pick, request, sign, token};

/// The probe routes answer the caller's id, or `null` for anonymous. `extra`
/// adds more probes; the app's `Core` is returned with it.
pub async fn probe_app(extra: Router<platform::Core>) -> Option<(TestApp, platform::Core)> {
    let pending = Pending::new(&[]).await?;
    let core = pending.core().await;
    let app = Router::new()
        .route("/api/v1/probe/maybe/", get(|MaybeUser(u): MaybeUser| async move { ok(&u.map(|u| u.id().to_owned())) }))
        .route(
            "/api/v1/probe/strict/",
            get(|MaybeUserStrict(u): MaybeUserStrict| async move { ok(&u.map(|u| u.id().to_owned())) }),
        )
        .merge(extra)
        .with_state(core.clone());
    Some((TestApp { app, pool: pending.pool.clone(), media: pending.media.clone(), upstream: pending.upstream }, core))
}

fn claims(id: &str, muid: &str, patch: &Value) -> String {
    let mut c = json!({
        "id": id, "muid": muid, "roles": [], "tokenType": "access",
        "expiry": (chrono::Utc::now() + chrono::Duration::hours(1)).format("%Y-%m-%d %H:%M:%S+00:00").to_string(),
    });
    for (k, v) in patch.as_object().unwrap() {
        c[k] = v.clone();
    }
    sign(&c)
}

async fn raw_header(t: &TestApp, path: &str, value: &str) -> Res {
    t.call(request("GET", path, None).header("authorization", value).body(Body::empty()).unwrap()).await
}

#[track_caller]
fn refused(res: &Res) {
    assert_eq!(res.status, 403, "{}", res.json);
    assert_eq!(res.json["statusCode"], 1000, "the client refreshes on 1000");
    assert_eq!(res.general(), Some("Token Expired or Invalid"));
}

#[tokio::test]
async fn maybe_user_treats_any_refused_token_as_anonymous() {
    let Some((t, _)) = probe_app(Router::new()).await else { return };
    let user = pick(&t.pool, PUBLIC, 11).await;
    let suspended = pick(&t.pool, "u.suspended_at IS NOT NULL", 2).await;
    let path = "/api/v1/probe/maybe/";

    assert_eq!(t.get(path, Some(&token(&user))).await.ok(), &json!(user.id));
    assert_eq!(t.get(path, None).await.ok(), &Value::Null);
    assert_eq!(raw_header(&t, path, "").await.ok(), &Value::Null);
    assert_eq!(raw_header(&t, path, "Bearer").await.ok(), &Value::Null);
    assert_eq!(raw_header(&t, path, "Basic abc").await.ok(), &Value::Null);
    let expired = claims(&user.id, &user.muid, &json!({"expiry": "2020-01-01 00:00:00+00:00"}));
    assert_eq!(t.get(path, Some(&expired)).await.ok(), &Value::Null);
    let refresh = claims(&user.id, &user.muid, &json!({"tokenType": "refresh"}));
    assert_eq!(t.get(path, Some(&refresh)).await.ok(), &Value::Null);
    assert_eq!(t.get(path, Some(&format!("{}x", token(&user)))).await.ok(), &Value::Null);
    assert_eq!(t.get(path, Some(&token(&suspended))).await.ok(), &Value::Null);
    let ghost = claims("no-such-user", "ghost@mulearn", &json!({}));
    assert_eq!(t.get(path, Some(&ghost)).await.ok(), &Value::Null);
}

#[tokio::test]
async fn strict_maybe_user_refuses_a_bad_token_but_not_a_missing_one() {
    let Some((t, _)) = probe_app(Router::new()).await else { return };
    let user = pick(&t.pool, PUBLIC, 12).await;
    let suspended = pick(&t.pool, "u.suspended_at IS NOT NULL", 3).await;
    let path = "/api/v1/probe/strict/";

    assert_eq!(t.get(path, Some(&token(&user))).await.ok(), &json!(user.id));
    assert_eq!(t.get(path, None).await.ok(), &Value::Null, "no token is anonymous");
    assert_eq!(
        raw_header(&t, path, "").await.ok(),
        &Value::Null,
        "an empty header is no token (Django `if auth_header`)"
    );
    let expired = claims(&user.id, &user.muid, &json!({"expiry": "2020-01-01 00:00:00+00:00"}));
    refused(&t.get(path, Some(&expired)).await);
    refused(&t.get(path, Some(&format!("{}x", token(&user)))).await);
    refused(&t.get(path, Some(&token(&suspended))).await);
    let res = raw_header(&t, path, "Basic abc").await;
    assert_eq!((res.status.as_u16(), res.json["statusCode"].clone()), (403, json!(1000)));
}
