//! Unit tests of the monthly review body.

use serde_json::{Value, json};

use super::*;

fn answers(v: &Value) -> Result<Answers, Value> {
    read(&Body::from_json(v.as_object().unwrap().clone())).map_err(|e| Value::Object(e.0))
}

#[test]
fn fields_follow_drf() {
    let e = answers(&json!({"rating": 6, "learnings": "x".repeat(2001), "x": 1})).unwrap_err();
    assert_eq!(e, json!({"x": ["Unknown field."]}));
    let e = answers(&json!({"rating": 6, "learnings": "x".repeat(2001), "leave_days": [1]})).unwrap_err();
    assert_eq!(
        e,
        json!({"rating": ["Ensure this value is less than or equal to 5."],
               "learnings": ["Ensure this field has no more than 2000 characters."]})
    );
    let a = answers(&json!({"rating": null, "learnings": " Rust ", "blockers": ""})).unwrap();
    assert_eq!(a.rating, Some(None));
    assert_eq!(a.remarks, [("learnings", Some("Rust".to_owned()))]);
    assert_eq!(a.blockers, Some(Some(String::new())));
}

#[test]
fn text_comes_from_the_answers_when_missing() {
    let a = answers(&json!({"rating": 4, "learnings": "Rust", "next_month_plan": ""})).unwrap();
    let (text, remarks) = validate(&a, None).unwrap();
    assert_eq!(text, "Learnings: Rust");
    assert_eq!(
        Value::Object(remarks),
        json!({"rating": 4, "learnings": "Rust", "challenges_faced": null, "next_month_plan": null})
    );
    let a = answers(&json!({"monthly_review": "  Mine  "})).unwrap();
    assert_eq!(validate(&a, None).unwrap().0, "Mine");
    let e = validate(&answers(&json!({"rating": 3})).unwrap(), None).unwrap_err();
    assert_eq!(Value::Object(e.0), json!({"monthly_review": [NO_TEXT]}));
}

#[test]
fn an_edit_keeps_unsent_answers_and_custom_text() {
    let old = json!({"rating": 2, "learnings": "Go"});
    let old = old.as_object().unwrap();
    let a = answers(&json!({"challenges_faced": "Time"})).unwrap();
    let (text, remarks) = validate(&a, Some((old, "Learnings: Go"))).unwrap();
    assert_eq!(text, "Learnings: Go\n\nChallenges Faced: Time");
    assert_eq!(remarks["rating"], 2);
    let (text, _) = validate(&a, Some((old, "My own words"))).unwrap();
    assert_eq!(text, "My own words");
    let a = answers(&json!({"monthly_review": "", "learnings": ""})).unwrap();
    assert!(validate(&a, Some((old, "My own words"))).is_err());
}
