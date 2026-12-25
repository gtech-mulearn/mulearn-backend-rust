//! Unit tests of [`super::validate`] and the pure helpers, one case per
//! branch of Django's `validate_update`.

use super::*;

fn stored(android: [&str; 3], ios: [&str; 3]) -> Value {
    let one = |v: [&str; 3]| json!({"min_version": v[0], "latest_version": v[1], "store_url": v[2]});
    json!({"android": one(android), "ios": one(ios)})
}

fn check(body: &Value, current: &Value) -> Checked {
    validate(body.as_object(), current)
}

fn empty() -> Value {
    stored(["", "", ""], ["", "", ""])
}

#[test]
fn an_empty_or_non_object_body_asks_for_settings() {
    let want = r#"Send the settings to change, e.g. {"android": {"latest_version": "1.4.0"}}."#;
    for body in [json!({}), json!([1]), json!(null)] {
        let out = check(&body, &empty());
        assert_eq!((out.general.as_slice(), out.fields.is_empty()), ([want.to_owned()].as_slice(), true));
    }
}

#[test]
fn unknown_platforms_and_fields_are_named_and_known_ones_still_checked() {
    let out = check(&json!({"web": {}, "x": 1, "android": {"colour": "red", "latest_version": "2.0.0"}}), &empty());
    assert_eq!(
        out.general,
        [
            "Unknown platform: web, x. Use android or ios.",
            "Unknown Android field: colour. Use min_version, latest_version, store_url.",
        ]
    );
    assert_eq!(
        out.changes,
        [Change { key: "app_android_latest_version".into(), old: String::new(), new: "2.0.0".into() }]
    );
    let out = check(&json!({"ios": "1.0.0"}), &empty());
    assert_eq!(out.general, ["iOS settings must be an object."]);
    assert!(out.fields.is_empty());
}

#[test]
fn each_value_is_text_trimmed_and_checked_by_field() {
    let body = json!({"android": {"min_version": 1, "latest_version": "v1", "store_url": "play.google.com"}});
    let out = check(&body, &empty());
    assert_eq!(
        Value::Object(out.fields),
        json!({"android": {
            "min_version": ["Android minimum version must be text."],
            "latest_version": ["Android latest version must be MAJOR.MINOR.PATCH, like 1.4.0."],
            "store_url": ["Android store link must be a link starting with https:// or http://."],
        }})
    );
    assert_eq!(out.general.len(), 3);
    assert_eq!(out.changes, []);
    let long = format!("https://a.com/{}", "x".repeat(90));
    let out = check(&json!({"ios": {"store_url": long}}), &empty());
    assert_eq!(out.general, ["iOS store link must be at most 100 characters."]);
}

#[test]
fn only_values_that_differ_change_and_null_unsets() {
    let current = stored(["1.0.0", "1.2.0", "https://p"], ["", "", ""]);
    let out = check(&json!({"android": {"min_version": " 1.0.0 ", "store_url": null}}), &current);
    assert_eq!(out.general, [""; 0]);
    assert_eq!(
        out.changes,
        [Change { key: "app_android_store_url".into(), old: "https://p".into(), new: String::new() }]
    );
}

#[test]
fn the_minimum_cannot_pass_the_latest_with_the_stored_other_one() {
    let current = stored(["1.0.0", "1.2.0", ""], ["", "", ""]);
    let out = check(&json!({"android": {"min_version": "1.10.0"}}), &current);
    assert_eq!(out.general, ["Android minimum version (1.10.0) can't be above the latest version (1.2.0)."]);
    assert_eq!(Value::Object(out.fields), json!({"android": {"min_version": [out.general[0].clone()]}}));
    let out = check(&json!({"android": {"min_version": "1.2.0"}}), &current);
    assert_eq!(out.general, [""; 0]);
    let out = check(&json!({"android": {"latest_version": "bad", "min_version": "9.9.9"}}), &current);
    assert_eq!(out.general, ["Android latest version must be MAJOR.MINOR.PATCH, like 1.4.0."]);
}

#[test]
fn keys_are_sorted_and_applied_changes_land_in_place() {
    assert_eq!(
        keys(),
        [
            "app_android_latest_version",
            "app_android_min_version",
            "app_android_store_url",
            "app_ios_latest_version",
            "app_ios_min_version",
            "app_ios_store_url",
        ]
    );
    let change = Change { key: "app_ios_latest_version".into(), old: String::new(), new: "3.0.0".into() };
    let next = applied(&empty(), &[change]);
    assert_eq!(next["ios"]["latest_version"], "3.0.0");
    assert_eq!(next["android"]["latest_version"], "");
    assert_eq!((field_name("min_version"), field_name("store_url")), ("minimum version", "store link"));
}

#[test]
fn a_failure_keeps_the_sentences_and_the_field_errors_beside_them() {
    let out = check(&json!({"ios": {"min_version": "x"}}), &empty());
    let ApiError::BadRequest { message, response } = out.into_error() else { panic!("not a 400") };
    assert_eq!(message.general, [json!("iOS minimum version must be MAJOR.MINOR.PATCH, like 1.4.0.")]);
    assert_eq!(
        Value::Object(message.extra),
        json!({"ios": {"min_version": ["iOS minimum version must be MAJOR.MINOR.PATCH, like 1.4.0."]}})
    );
    assert_eq!(*response, json!({}));
}
