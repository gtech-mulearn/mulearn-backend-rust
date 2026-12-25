//! Unit tests of the timesheet bodies.

use serde_json::{Value, json};

use super::*;

fn body(v: &Value) -> Body {
    Body::from_json(v.as_object().unwrap().clone())
}

fn errors(v: &Value, partial: bool) -> Value {
    Value::Object(read(&body(v), partial).unwrap_err().0)
}

const TEXT: &str = "Worked on the login page and its tests today.";

#[test]
fn a_submit_needs_date_description_and_hours() {
    assert_eq!(
        errors(&json!({}), false),
        json!({"entry_date": ["This field is required."], "description": ["This field is required."],
               "hours": ["This field is required."]})
    );
    let f = read(&body(&json!({"entry_date": "2026-03-05", "description": TEXT, "hours": "7.5"})), false).unwrap();
    assert_eq!(f.entry_date.unwrap().to_string(), "2026-03-05");
    assert_eq!(f.hours.unwrap().text, "7.50");
    assert_eq!(f.task, None);
}

#[test]
fn fields_follow_drf() {
    let e = errors(
        &json!({"entry_date": "05/03/2026", "description": "short", "hours": "100", "blockers": "x".repeat(1001),
               "edit_reason": "y".repeat(301)}),
        false,
    );
    assert_eq!(e["entry_date"], json!(["Date has wrong format. Use one of these formats instead: YYYY-MM-DD."]));
    assert_eq!(e["description"], json!([DESCRIPTION_SHORT]));
    assert_eq!(e["hours"], json!(["Ensure that there are no more than 2 digits before the decimal point."]));
    assert_eq!(e["blockers"], json!(["Ensure this field has no more than 1000 characters."]));
    assert_eq!(e["edit_reason"], json!(["Ensure this field has no more than 300 characters."]));
    assert_eq!(errors(&json!({"bad": 1, "hours": 1}), false), json!({"bad": ["Unknown field."]}));
    assert_eq!(errors(&json!({"hours": null}), true), json!({"hours": ["This field may not be null."]}));
    assert_eq!(errors(&json!({"description": "   "}), true), json!({"description": ["This field may not be blank."]}));
}

#[test]
fn task_entries_take_only_what_an_intern_may_set() {
    let e = errors(&json!({"task": [{"task_id": "a", "status": "NOT_STARTED"}, {"status": "DONE", "x": 1}, {}]}), true);
    assert_eq!(
        e["task"],
        json!([{"status": ["\"NOT_STARTED\" is not a valid choice."]}, {"x": ["Unknown field."]},
               {"task_id": ["This field is required."], "status": ["This field is required."]}])
    );
    let f = read(&body(&json!({"task": [{"task_id": " a ", "status": "ON_HOLD", "remark": null}]})), true).unwrap();
    assert_eq!(f.task, Some(Some(vec![Entry { task_id: "a".into(), status: "ON_HOLD".into(), remark: None }])));
    assert_eq!(read(&body(&json!({"task": null})), true).unwrap().task, Some(None));
}

#[test]
fn an_edit_reason_may_not_be_blank_on_edit_only() {
    assert_eq!(errors(&json!({"edit_reason": ""}), true), json!({"edit_reason": ["This field may not be blank."]}));
    let f =
        read(&body(&json!({"entry_date": "2026-03-05", "description": TEXT, "hours": 1, "edit_reason": ""})), false);
    assert_eq!(f.unwrap().edit_reason, Some(Some(String::new())));
    let f = read(&body(&json!({"blockers": null, "end_of_day_note": ""})), true).unwrap();
    assert_eq!((f.blockers, f.end_of_day_note), (Some(None), Some(Some(String::new()))));
}

#[test]
fn hours_rules_and_errors() {
    let h = |v| decimal(&json!(v), 4).unwrap();
    assert!(check_hours(&h("24")).is_ok());
    assert_eq!(Value::Object(check_hours(&h("0")).unwrap_err().0), json!({"hours": ["Hours must be greater than 0."]}));
    assert_eq!(
        Value::Object(check_hours(&h("24.01")).unwrap_err().0),
        json!({"hours": ["Hours cannot exceed 24 in a single day."]})
    );
    assert!(check_hours(&h("-1")).is_err());
}
