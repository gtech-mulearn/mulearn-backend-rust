use serde_json::json;

use super::*;

fn body(v: &Value) -> Body {
    Body::from_json(v.as_object().unwrap().clone())
}

fn errors(e: Errors) -> Value {
    Value::Object(e.0)
}

#[test]
fn a_full_create_body_is_read() {
    let got = create(&body(&json!({"user": " a@mulearn ", "task": "#t", "karma": "40", "month": "May", "week": "W2"})));
    assert_eq!(
        got,
        Ok(Create { user: "a@mulearn".into(), task: "#t".into(), karma: 40, month: "May".into(), week: "W2".into() })
    );
}

#[test]
fn missing_create_fields_use_the_serializer_texts() {
    let e = errors(create(&body(&json!({}))).unwrap_err());
    assert_eq!(
        e,
        json!({
            "user": ["user field must not be left blank."],
            "task": ["task field must not be left blank."],
            "karma": ["karma field must not be left blank."],
            "month": ["month field must not be left blank."],
            "week": ["week field must not be left blank."],
        })
    );
}

#[test]
fn every_bad_create_field_is_reported_together() {
    let e = errors(
        create(&body(&json!({"user": "", "task": null, "karma": 0, "month": "may", "week": "W6"}))).unwrap_err(),
    );
    assert_eq!(e["user"], json!(["This field may not be blank."]));
    assert_eq!(e["task"], json!(["This field may not be null."]));
    assert_eq!(e["karma"], json!([BAD_KARMA]));
    assert_eq!(e["month"], json!([month_refusal()]));
    assert_eq!(e["week"], json!([week_refusal()]));
    let e = errors(
        create(&body(&json!({"user": "u", "task": "t", "karma": null, "month": "May", "week": "W1"}))).unwrap_err(),
    );
    assert_eq!(e, json!({"karma": ["This field may not be null."]}));
}

#[test]
fn karma_is_bounded_on_both_sides() {
    assert_eq!(karma(&json!(1)), Ok(1));
    assert_eq!(karma(&json!(KARMA_MAX)), Ok(i32::MAX));
    for bad in [json!(-5), json!(0), json!(KARMA_MAX + 1), json!("99999999999999999999")] {
        assert_eq!(karma(&bad), Err(BAD_KARMA.into()), "{bad}");
    }
    assert_eq!(karma(&json!(true)), Err("A valid integer is required.".into()));
    assert_eq!(karma(&json!(2.5)), Err("A valid integer is required.".into()));
}

#[test]
fn unknown_fields_are_refused_alone() {
    let e = errors(create(&body(&json!({"user": "", "is_admin": true}))).unwrap_err());
    assert_eq!(e, json!({"is_admin": ["Unknown field."]}));
    let e = errors(edit(&body(&json!({"karma": 5}))).unwrap_err());
    assert_eq!(e, json!({"karma": ["Unknown field."]}));
}

#[test]
fn an_edit_reads_only_what_was_sent() {
    assert_eq!(edit(&body(&json!({}))), Ok(Edit::default()));
    let got = edit(&body(&json!({"hashtag": "#x", "new_karma": 7, "new_week": "W5"}))).unwrap();
    assert_eq!(got, Edit { task: Some("#x".into()), karma: Some(7), week: Some("W5".into()), ..Edit::default() });
    let e = errors(edit(&body(&json!({"new_user": "", "new_karma": null, "new_month": "Jan"}))).unwrap_err());
    assert_eq!(
        e,
        json!({
            "new_user": ["This field may not be blank."],
            "new_karma": ["This field may not be null."],
            "new_month": [month_refusal()],
        })
    );
}

#[test]
fn months_and_weeks_match_exactly() {
    assert_eq!(month("December"), Ok("December".into()));
    assert!(month("december").is_err() && month(" May").is_err());
    assert_eq!(week("W1"), Ok("W1".into()));
    assert!(week("w1").is_err() && week("").is_err());
}
