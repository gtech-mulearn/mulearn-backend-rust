//! Unit tests for `form` (DRF field rules and messages).

use super::*;
use serde_json::json;

fn headers(ct: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(http::header::CONTENT_TYPE, ct.parse().unwrap());
    h
}

#[test]
fn parses_like_drf() {
    assert!(Body::parse(&HeaderMap::new(), b"{\"a\":1}").unwrap().get("a").is_none());
    let j = Body::parse(&headers("application/json; charset=utf-8"), b"{\"a\":1}").unwrap();
    assert_eq!(j.get("a"), Some(&json!(1)));
    let f = Body::parse(&headers("application/x-www-form-urlencoded"), b"a=1&a=2&b=").unwrap();
    assert_eq!(f.get("a"), Some(&json!("2")));
    assert_eq!(f.list("a").unwrap().unwrap().len(), 2);
    assert!(f.is_form());
    assert!(Body::parse(&headers("application/json"), b"{").is_err());
    assert!(Body::parse(&headers("text/plain"), b"x").is_err());
    let list = Body::parse(&headers("application/json"), b"[1]").unwrap();
    assert!(list.shape_error().is_some());
    assert!(Body::parse(&headers("application/json"), b"").unwrap().get("a").is_none());
}

#[test]
fn json_list_errors() {
    let b = Body::from_json(json!({"a": "x", "n": null}).as_object().unwrap().clone());
    assert_eq!(b.list("a").unwrap().unwrap_err(), "Expected a list of items but got type \"str\".");
    assert_eq!(b.list("n").unwrap().unwrap_err(), NULL);
    assert!(b.list("missing").is_none());
}

#[test]
fn errors_collect_per_field() {
    let mut e = Errors::default();
    e.add("email", "one");
    e.add("email", "two");
    assert_eq!(Value::Object(e.0.clone()), json!({"email": ["one", "two"]}));
    assert!(!e.is_empty());
}

#[test]
fn char_rules() {
    let spec = CharSpec::text(3);
    assert_eq!(char_field(&json!(null), &spec), Err(NULL.into()));
    assert_eq!(char_field(&json!(""), &spec), Err(BLANK.into()));
    assert_eq!(char_field(&json!(12), &spec), Ok(Some("12".into())));
    assert_eq!(char_field(&json!(null), &CharSpec::optional(3)), Ok(None));
    assert!(char_field(&json!("a\0"), &spec).is_err());
    assert_eq!(char_field(&json!("\u{1c}ab\u{1f}"), &spec), Ok(Some("ab".into())));
}

#[test]
fn uuid_and_date_edges() {
    assert_eq!(uuid_field(&json!(1)).unwrap(), "00000000-0000-0000-0000-000000000001");
    assert_eq!(uuid_field(&json!([1])).unwrap_err(), "Must be a valid UUID.");
    assert_eq!(uuid_field(&json!(-1)).unwrap_err(), "Must be a valid UUID.");
    assert_eq!(uuid_field(&json!(true)).unwrap(), "00000000-0000-0000-0000-000000000001");
    assert!(date_field(&json!("2001-02-30")).is_err());
    assert!(date_field(&json!(5)).is_err());
    assert_eq!(date_field(&json!(null)), Ok(None));
    assert_eq!(boolean_field(&json!(null), true), Ok(None));
    assert!(boolean_field(&json!(null), false).is_err());
    assert!(boolean_field(&json!(2), false).is_err());
}

#[test]
fn form_empty_reads_as_null_only_for_nullable_fields_without_blank() {
    let f = Body::parse(&headers("application/x-www-form-urlencoded"), b"dept=&name=&org=%20a%20").unwrap();
    let nullable = CharSpec { allow_null: true, allow_blank: false, ..CharSpec::text(36) };
    assert_eq!(f.char("dept", &nullable, false), Ok(None));
    assert_eq!(f.char("name", &CharSpec::text(36), true), Err(BLANK.into()));
    assert_eq!(f.char("name", &CharSpec::optional(36), false), Ok(Some(String::new())));
    assert_eq!(f.char("org", &CharSpec::text(36), true), Ok(Some("a".into())));
    assert_eq!(f.char("missing", &CharSpec::text(36), true), Err(REQUIRED.into()));
    let j = Body::parse(&headers("application/json"), br#"{"dept": "", "nil": null}"#).unwrap();
    assert_eq!(j.char("dept", &nullable, false), Err(BLANK.into()));
    assert_eq!(j.char("nil", &nullable, false), Ok(None));
    assert_eq!(j.char("nil", &CharSpec::text(36), true), Err(NULL.into()));
}

#[test]
fn keys_come_once_in_order() {
    let f = Body::parse(&headers("application/x-www-form-urlencoded"), b"b=1&a=2&b=3").unwrap();
    assert_eq!(f.keys().collect::<Vec<_>>(), ["b", "a"]);
    let j = Body::parse(&headers("application/json"), b"{\"z\":1,\"y\":2}").unwrap();
    assert_eq!(j.keys().collect::<Vec<_>>(), ["z", "y"]);
}
