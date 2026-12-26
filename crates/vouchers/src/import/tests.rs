use serde_json::{Value, json};

use super::check::*;
use super::*;
use crate::form::{month_refusal, week_refusal};
use crate::lookup::Key;

fn row(v: &Value) -> Row {
    v.as_object().unwrap().clone()
}

fn known() -> Known {
    let user = |id: &str, muid: &str| Holder { id: id.into(), muid: muid.into(), full_name: format!("{id} name") };
    let task = |id: &str, tag: &str| TaskRef { id: id.into(), hashtag: tag.into() };
    Known::new(
        vec![user("u1", "Asha@Mulearn"), user("me", "me@mulearn")],
        vec![task("t1", "#Task"), task("t2", "#twin"), task("t3", "#TWIN")],
    )
}

fn good() -> Value {
    json!({"muid": "asha@mulearn", "karma": 40, "hashtag": "#task", "month": "May", "week": "W2",
           "description": "d", "event": null})
}

fn with(key: &str, value: Value) -> Row {
    let mut r = row(&good());
    r.insert(key.into(), value);
    r
}

fn error(r: &Row) -> String {
    check(0, r, &known(), "caller").unwrap_err()
}

#[test]
fn a_good_row_names_its_holder_and_task_casefolded() {
    let v = check(3, &row(&good()), &known(), "caller").unwrap();
    assert_eq!((v.at, v.holder.id.as_str(), v.hashtag.as_str()), (3, "u1", "#Task"));
    assert_eq!(
        v.draft.key,
        Key { user_id: "u1".into(), task_id: "t1".into(), month: "May".into(), week: Some("W2".into()) }
    );
    assert_eq!((v.draft.karma, v.draft.description.as_deref(), v.draft.event.as_deref()), (40, Some("d"), None));
}

#[test]
fn checks_run_in_order_with_django_texts() {
    assert_eq!(error(&with("muid", json!("nobody"))), "Invalid muid: nobody");
    assert_eq!(error(&with("muid", Value::Null)), "Invalid muid: None");
    assert_eq!(check(0, &with("muid", json!("me@mulearn")), &known(), "me").unwrap_err(), crate::form::SELF_ISSUE);
    assert_eq!(error(&with("hashtag", json!("#none"))), "Invalid task hashtag: #none");
    assert_eq!(error(&with("hashtag", json!("#twin"))), crate::lookup::SHARED_HASHTAG);
    assert_eq!(error(&with("karma", json!(0))), "Karma cannot be 0");
    assert_eq!(error(&with("karma", Value::Null)), "karma: This field may not be null.");
    assert_eq!(error(&with("karma", json!(-3))), "karma: Ensure this value is greater than or equal to 1.");
    assert_eq!(
        error(&with("karma", json!(2_147_483_648_i64))),
        "karma: Ensure this value is less than or equal to 2147483647."
    );
    assert_eq!(error(&with("karma", json!("ten"))), "karma: A valid integer is required.");
    assert_eq!(error(&with("month", Value::Null)), "Month cannot be empty");
    assert_eq!(error(&with("month", json!("may"))), month_refusal());
    assert_eq!(error(&with("week", json!("W9"))), week_refusal());
    assert_eq!(
        error(&with("description", json!("x".repeat(51)))),
        "description: Ensure this field has no more than 50 characters."
    );
    assert_eq!(error(&with("event", json!(true))), "event: Not a valid string.");
}

#[test]
fn the_first_failure_wins() {
    let mut r = with("hashtag", json!("#none"));
    r.insert("karma".into(), json!(0));
    assert_eq!(error(&r), "Invalid task hashtag: #none");
}

#[test]
fn blank_optional_cells_are_null() {
    let mut r = with("week", Value::Null);
    r.insert("description".into(), json!("  "));
    r.remove("event");
    let v = check(0, &r, &known(), "caller").unwrap();
    assert_eq!((v.draft.key.week, v.draft.description, v.draft.event), (None, None, None));
    assert_eq!(check(0, &with("karma", json!(7.0)), &known(), "caller").unwrap().draft.karma, 7);
}

#[test]
fn a_repeated_row_fails_and_the_first_is_kept() {
    let rows =
        vec![row(&good()), with("description", json!("other")), with("week", json!("W3")), with("muid", json!("x"))];
    let out = classify(&rows, &known(), "caller");
    assert_eq!(out.valid.iter().map(|v| v.at).collect::<Vec<_>>(), [0, 2]);
    assert_eq!(out.failed, [(1, REPEATED.to_owned()), (3, "Invalid muid: x".to_owned())]);
}

#[test]
fn rows_echo_text_and_succeed_with_the_stored_names() {
    let r = row(&json!({"muid": "a", "karma": 1.5, "week": true, "event": "", "extra": 1}));
    let v = failed_row(&r, "e");
    assert_eq!(v["karma"], "1.5");
    assert_eq!(v["week"], "True");
    assert_eq!(v["event"], "");
    assert!(v.get("extra").is_none(), "extra columns are dropped");
    let valid = check(0, &row(&good()), &known(), "caller").unwrap();
    assert_eq!(
        success_row(&valid, "P0101260003"),
        json!({"muid": "Asha@Mulearn", "code": "P0101260003", "user": "u1 name", "task": "#Task", "karma": 40,
               "month": "May", "week": "W2", "description": "d", "event": null})
    );
}

#[test]
fn lookups_name_each_text_once() {
    let rows = vec![
        row(&json!({"muid": "b"})),
        row(&json!({"muid": "a"})),
        row(&json!({"muid": "b"})),
        row(&json!({"muid": ""})),
    ];
    assert_eq!(named(&rows, "muid"), ["a", "b"]);
    assert_eq!(named(&rows, "hashtag"), Vec::<String>::new());
}

#[test]
fn the_caps_are_the_owner_defaults() {
    assert_eq!((MAX_FILE, MAX_ROWS, SPEC.rows), (5 * 1024 * 1024, 1000, 1000));
    assert_eq!(SPEC.headers, HEADERS);
}
