//! Unit tests of [`super`]: the envelope schemas match the wire, and the base
//! document is sound.

use serde_json::{Value, json};
use utoipa::PartialSchema;

use super::*;

fn base_json() -> Value {
    serde_json::to_value(base()).unwrap()
}

#[test]
fn envelopes_serialize_with_the_wire_keys_in_order() {
    let ok = Envelope { has_error: false, status_code: 200, message: Message { general: vec![] }, response: Empty {} };
    assert_eq!(
        serde_json::to_string(&ok).unwrap(),
        r#"{"hasError":false,"statusCode":200,"message":{"general":[]},"response":{}}"#
    );
    let token =
        TokenRejected { has_error: true, message: Message { general: vec![json!("Empty Token")] }, status_code: 1000 };
    assert_eq!(
        serde_json::to_string(&Refused::Token(token)).unwrap(),
        r#"{"hasError":true,"message":{"general":["Empty Token"]},"statusCode":1000}"#,
        "the token refusal keeps Django's key order and has no response"
    );
}

#[test]
fn the_pagination_schema_names_the_wire_keys() {
    let schema = serde_json::to_value(Pagination::schema()).unwrap();
    let keys: Vec<&str> = schema["properties"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["count", "totalPages", "isNext", "isPrev", "nextPage"]);
    assert_eq!(schema["required"], json!(["count", "totalPages", "isNext", "isPrev"]), "nextPage may be null");
}

#[test]
fn the_base_document_is_sound() {
    let doc = base_json();
    assert_eq!(check::dangling_refs(&doc), Vec::<String>::new());
    let schemas = doc["components"]["schemas"].as_object().unwrap();
    for name in [
        "Message",
        "Empty",
        "Pagination",
        "Refusal",
        "TokenRejected",
        "Refused",
        "ErrorId",
        "Envelope_ErrorId",
        "FileBytes",
    ] {
        assert!(schemas.contains_key(name), "{name} is registered");
    }
    let responses = doc["components"]["responses"].as_object().unwrap();
    assert_eq!(
        responses.keys().collect::<Vec<_>>(),
        ["BadRequest", "Forbidden", "ServerError", "TooManyRequests"],
        "sorted"
    );
    assert_eq!(doc["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc["info"]["license"]["name"], "MIT");
}

#[test]
fn a_403_is_either_refusal() {
    let refused = &base_json()["components"]["schemas"]["Refused"];
    let one_of: Vec<&str> = refused["oneOf"].as_array().unwrap().iter().filter_map(|s| s["$ref"].as_str()).collect();
    assert_eq!(one_of, ["#/components/schemas/TokenRejected", "#/components/schemas/Refusal"]);
    let token = &base_json()["components"]["schemas"]["TokenRejected"];
    assert_eq!(token["additionalProperties"], json!(false), "else a permission refusal matches both");
}

#[test]
fn checks_find_what_they_look_for() {
    let p = |n: &str| json!({"name": n, "in": "path"});
    let doc = json!({"paths": {
        "/a/{id}/": {"parameters": [p("id")], "get": {"operationId": "a"}, "delete": {"operationId": "a"}},
        "/b/": {"post": {"parameters": [p("stray")]}}}});
    assert_eq!(check::path_param_mismatches(&doc), ["POST /b/"], "path-level parameters count for every method");
    assert_eq!(check::operation_id_problems(&doc), ["duplicate a", "missing POST /b/"]);
    assert_eq!(check::fill("/a/{id}/"), "/a/x/");
    assert_eq!(check::fill("/no/params/"), "/no/params/");
    assert_eq!(check::operations(&json!({})), Vec::<(String, String)>::new());
    assert_eq!(check::dangling_refs(&json!({"$ref": "https://elsewhere/x"})), Vec::<String>::new(), "only local refs");
}
