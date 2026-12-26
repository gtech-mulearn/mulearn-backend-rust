//! Without the `MEDIA_*` settings: the `media/` routes are the API's JSON
//! 404, the file route still serves, and covers stay on disk.

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::json;

use super::harness::{OFF, SERVICE_KEY};
use crate::common::{PNG, Pending, TestApp, admin, request, token};

#[tokio::test]
async fn media_routes_are_missing_and_files_still_serve() {
    let Some(pending) = Pending::new(&OFF).await else { return };
    std::fs::write(pending.media.join("x.png"), PNG).unwrap();
    let t = pending.start().await;
    let user = admin(&t.pool).await;
    let body = json!({"purpose": "ig_cover", "content_type": "image/png", "size_bytes": 5});
    let calls = [
        t.json("POST", "media/uploads/", Some(&token(&user)), &body).await,
        t.call(
            request("POST", "media/internal/uploads/upl_AAAAAAAAAAAAAAAAAAAAAA/complete/", None)
                .header("x-media-service-key", SERVICE_KEY)
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await,
        t.call(
            request("GET", "media/internal/med_AAAAAAAAAAAAAAAAAAAAAA/resolve/", None)
                .header("x-media-service-key", SERVICE_KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await,
    ];
    for res in calls {
        assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::NOT_FOUND, &json!(404)), "{}", res.json);
    }
    let file = t.get("/muback-media/x.png", None).await;
    assert_eq!((file.status, &file.bytes[..]), (StatusCode::OK, PNG));
}

/// An app with the worker off, for the disk cover tests.
pub async fn disk_only() -> Option<TestApp> {
    Some(Pending::new(&OFF).await?.start().await)
}
