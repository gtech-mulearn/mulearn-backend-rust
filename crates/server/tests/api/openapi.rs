//! The API description against the running router: every documented
//! operation is routed, the description is served only when turned on, and
//! [`conforms`] checks a real answer against what its operation documents.
//! Module tests call [`conforms`] on the answers they already check.

use std::sync::LazyLock;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use platform::http::Unrouted;
use platform::openapi::check;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::common::{Pending, Res, TestApp};

/// The description, as JSON.
static DOC: LazyLock<Value> = LazyLock::new(|| serde_json::to_value(server::openapi::document()).unwrap());

/// Fails unless `res`, the answer to `method` on the path `template` (as
/// documented, `{id}` and all), is one its operation documents: the status,
/// the content type, and for JSON the body against its schema.
pub fn conforms(method: &str, template: &str, res: &Res) {
    let status = res.status.as_u16();
    let documented = check::response(&DOC, method, template, status)
        .unwrap_or_else(|| panic!("{method} {template} does not document {status}: {}", res.json));
    let media = res.headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("");
    let media = media.split(';').next().unwrap_or("").trim();
    let content = documented["content"]
        .get(media)
        .unwrap_or_else(|| panic!("{method} {template} {status} does not document {media}"));
    if media == "application/json" {
        let mut schema = content["schema"].clone();
        schema["components"] = DOC["components"].clone(); // so `#/components/...` resolves
        let validator = jsonschema::draft202012::new(&schema).expect("a valid schema");
        let errors: Vec<String> =
            validator.iter_errors(&res.json).map(|e| format!("{} at {}", e, e.instance_path())).collect();
        assert!(errors.is_empty(), "{method} {template} {status}: {errors:#?}\n{}", res.json);
    }
}

/// An app with the description served.
async fn with_description() -> Option<TestApp> {
    Some(Pending::new(&[("MULEARN_RS_OPENAPI", "true")]).await?.start().await)
}

#[tokio::test]
async fn every_documented_operation_is_routed() {
    let Some(t) = with_description().await else { return };
    let operations = check::operations(&DOC);
    assert_ne!(operations.len(), 0);
    for (method, template) in operations {
        // No token: the route refuses before it reads a body or writes a row.
        let req = Request::builder()
            .method(Method::from_bytes(method.as_bytes()).unwrap())
            .uri(check::fill(&template))
            .body(Body::empty())
            .unwrap();
        let res = t.app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.extensions().get::<Unrouted>(), None, "{method} {template} is documented but not routed");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{method} {template} needs a token");
    }
}

#[tokio::test]
async fn the_description_is_served_only_when_turned_on() {
    let Some(off) = TestApp::start().await else { return };
    let res = off.app.clone().oneshot(Request::get(server::openapi::PATH).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!((res.status(), res.extensions().get::<Unrouted>()), (StatusCode::NOT_FOUND, Some(&Unrouted)));
    let Some(on) = with_description().await else { return };
    let res = on.get(server::openapi::PATH, None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json, *DOC);
    assert!(res.headers.contains_key("x-request-id"), "behind the shared layers like every route");
}

#[test]
fn conforms_refuses_an_answer_the_description_does_not_allow() {
    let template = format!("{}/", vouchers::PREFIX);
    let res = |status: u16, body: Value| Res {
        status: StatusCode::from_u16(status).unwrap(),
        headers: [(axum::http::header::CONTENT_TYPE, "application/json".parse().unwrap())].into_iter().collect(),
        bytes: body.to_string().into(),
        json: body,
    };
    let token = json!({"hasError": true, "message": {"general": ["Empty Token"]}, "statusCode": 1000});
    conforms("GET", &template, &res(403, token.clone()));
    let mut extra = token;
    extra["response"] = json!({});
    extra["statusCode"] = json!(403);
    conforms("GET", &template, &res(403, extra.clone()));
    for (status, body) in [(403, json!({"hasError": true})), (418, extra)] {
        let caught = std::panic::catch_unwind(|| conforms("GET", &template, &res(status, body)));
        assert!(caught.is_err(), "{status} passed");
    }
}
