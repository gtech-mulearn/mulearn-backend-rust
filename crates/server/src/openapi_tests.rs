//! Unit tests of [`super`]: the description is sound, its parts agree, the
//! committed copy is current, and the route serves it.

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use platform::openapi::check;
use serde_json::Value;
use tower::ServiceExt;

use super::*;

fn doc() -> Value {
    serde_json::to_value(document()).unwrap()
}

#[test]
fn the_description_is_sound() {
    let doc = doc();
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(check::dangling_refs(&doc), Vec::<String>::new(), "every $ref resolves");
    assert_eq!(check::path_param_mismatches(&doc), Vec::<String>::new(), "path parameters match the paths");
    assert_eq!(check::operation_id_problems(&doc), Vec::<String>::new(), "operation ids are present and unique");
    for (method, path) in check::operations(&doc) {
        let op = &doc["paths"][&path][method.to_lowercase()];
        assert!(op["tags"].as_array().is_some_and(|t| t.len() == 1), "{method} {path} has one tag");
        assert!(op["summary"].as_str().is_some_and(|s| !s.is_empty()), "{method} {path} has a summary");
        assert!(op["responses"].get("200").is_some(), "{method} {path} documents its success");
    }
}

#[test]
fn each_part_sits_under_its_prefix() {
    let doc = doc();
    for (prefix, part) in parts() {
        let part = serde_json::to_value(part).unwrap();
        for path in part["paths"].as_object().unwrap().keys() {
            assert!(path.starts_with('/'), "{prefix}: {path} is relative to the prefix");
            assert!(doc["paths"].get(format!("{prefix}{path}")).is_some(), "{prefix}{path} is in the description");
        }
    }
}

#[test]
fn parts_never_give_one_schema_name_two_meanings() {
    // Nesting keeps the first schema of a name and drops the rest silently.
    let parts: Vec<(&str, Value)> = parts().into_iter().map(|(p, d)| (p, serde_json::to_value(d).unwrap())).collect();
    let base = serde_json::to_value(platform::openapi::base()).unwrap();
    let all = std::iter::once(("platform", base)).chain(parts).collect::<Vec<_>>();
    for (i, (a, da)) in all.iter().enumerate() {
        for (b, db) in &all[i + 1..] {
            let (Some(sa), Some(sb)) =
                (da["components"]["schemas"].as_object(), db["components"]["schemas"].as_object())
            else {
                continue;
            };
            for (name, schema) in sa {
                assert!(sb.get(name).is_none_or(|other| other == schema), "{a} and {b} both define {name}");
            }
        }
    }
}

#[test]
fn the_committed_copy_is_current() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/openapi.json");
    let fresh = json().unwrap();
    if std::env::var_os("MULEARN_RS_BLESS_OPENAPI").is_some() {
        std::fs::write(&path, &fresh).unwrap();
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(committed == fresh, "docs/api/openapi.json is stale: rerun with MULEARN_RS_BLESS_OPENAPI=1");
}

#[tokio::test]
async fn the_route_serves_the_description_as_json() {
    let res = router().oneshot(Request::get(PATH).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "application/json");
    let body = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    assert_eq!(body, json().unwrap().as_bytes());
}

#[tokio::test]
async fn a_description_that_cannot_render_is_a_500() {
    let res = answer(Err("broken".into()));
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
