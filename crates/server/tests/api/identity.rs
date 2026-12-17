use serde_json::json;

use crate::common::{Pending, TestApp};

#[tokio::test]
async fn login_proxy_follows_django_rules() {
    let Some(t) = TestApp::start().await else { return };
    let path = "auth/user-authentication/";

    let ok = t.json("POST", path, None, &json!({"emailOrMuid": "ok@mulearn.test", "password": "pw", "extra": 1})).await;
    assert_eq!(ok.general(), Some("Access Granted"));
    let body = ok.ok();
    assert_eq!(body["accessToken"], "access-t");
    assert_eq!(
        body["forwarded"],
        json!({"emailOrMuid": "ok@mulearn.test", "password": "pw"}),
        "only the two fields go upstream"
    );

    // Form bodies work too.
    let form = t.form("POST", path, None, "emailOrMuid=ok%40mulearn.test&password=pw").await;
    assert_eq!(form.ok()["refreshToken"], "refresh-t");

    t.json("POST", path, None, &json!({"emailOrMuid": "x@mulearn.test", "password": "pw"}))
        .await
        .assert_bad("Invalid credentials");
    t.json("POST", path, None, &json!({"emailOrMuid": "plain@mulearn.test", "password": "pw"}))
        .await
        .assert_bad("Authentication failed");
    t.json("POST", path, None, &json!({"emailOrMuid": "list@mulearn.test", "password": "pw"}))
        .await
        .assert_bad("Authentication failed");
    t.json("POST", path, None, &json!({"emailOrMuid": "html@mulearn.test", "password": "pw"}))
        .await
        .assert_bad(identity::SERVER_ERROR);
    t.json("POST", path, None, &json!({"emailOrMuid": "ok@mulearn.test", "password": ""}))
        .await
        .assert_bad("Email and password are required");
}

#[tokio::test]
async fn token_proxies_forward_the_right_field_names() {
    let Some(t) = TestApp::start().await else { return };

    let g = t.json("POST", "auth/google-mobile/", None, &json!({"idToken": "g-1"})).await;
    assert_eq!(g.general(), Some("Access Granted"));
    assert_eq!(g.ok()["forwarded"], json!({"id_token": "g-1"}));
    assert_eq!(g.ok()["requestId"], g.headers["x-request-id"].to_str().unwrap(), "the generated id goes upstream");
    let traced = t
        .call(
            crate::common::request("POST", "auth/google-mobile/", None)
                .header("content-type", "application/json")
                .header("x-request-id", "nginx-rid-7")
                .body(axum::body::Body::from(r#"{"idToken": "g-2"}"#))
                .unwrap(),
        )
        .await;
    assert_eq!(traced.ok()["requestId"], "nginx-rid-7", "nginx's id goes upstream");
    t.json("POST", "auth/google-mobile/", None, &json!({})).await.assert_bad("ID token is required");

    let a = t.json("POST", "auth/apple-mobile/", None, &json!({"identityToken": "a-1", "email": "me@x.test"})).await;
    assert_eq!(a.ok()["forwarded"], json!({"identity_token": "a-1", "email": "me@x.test"}));
    let a = t.json("POST", "auth/apple-mobile/", None, &json!({"identity_token": "a-2"})).await;
    assert_eq!(a.ok()["forwarded"], json!({"identity_token": "a-2"}));
    t.json("POST", "auth/apple-mobile/", None, &json!({"email": "me@x.test"}))
        .await
        .assert_bad("Identity token is required");

    let r = t.json("POST", "auth/refresh-token/", None, &json!({"refresh_token": "r-1"})).await;
    assert_eq!(r.general(), None, "refresh has no general message");
    assert_eq!(r.ok()["forwarded"], json!({"refreshToken": "r-1"}));
    t.json("POST", "auth/refresh-token/", None, &json!({})).await.assert_bad("Refresh token is required");

    // A content type DRF has no parser for.
    let text = t
        .call(
            crate::common::request("POST", "auth/refresh-token/", None)
                .header("content-type", "text/plain")
                .body(axum::body::Body::from("refreshToken=r"))
                .unwrap(),
        )
        .await;
    assert_eq!((text.status.as_u16(), text.json["statusCode"].clone()), (415, json!(415)), "{}", text.json);

    // A body DRF cannot parse.
    let bad = t
        .call(
            crate::common::request("POST", "auth/refresh-token/", None)
                .header("content-type", "application/json")
                .body(axum::body::Body::from("{not json"))
                .unwrap(),
        )
        .await;
    assert_eq!(bad.status, 400, "{}", bad.json);
}

#[tokio::test]
async fn unreachable_authserver_is_a_400_not_a_500() {
    // A port that was free a moment ago: nothing listens there.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let auth = format!("http://127.0.0.1:{port}");
    let Some(pending) = Pending::new(&[("AUTH_DOMAIN", &auth)]).await else { return };
    let t = pending.start().await;
    t.json("POST", "auth/refresh-token/", None, &json!({"refreshToken": "r"})).await.assert_bad(identity::SERVER_ERROR);
}
