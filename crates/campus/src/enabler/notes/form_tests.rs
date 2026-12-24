use chrono::NaiveDate;
use platform::form::Body;
use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 25).unwrap()
}

fn body(v: &Value) -> Body {
    Body::from_json(v.as_object().unwrap().clone())
}

fn errors(r: Result<Draft, Errors>) -> Value {
    Value::Object(r.unwrap_err().0)
}

#[test]
fn a_create_needs_a_note_and_takes_the_defaults_later() {
    assert_eq!(
        errors(draft(&body(&json!({})), &CREATE_KEYS, true, today())),
        json!({"note": ["This field is required."]})
    );
    let d = draft(&body(&json!({"note": " Visit ", "priority": "HIGH"})), &CREATE_KEYS, true, today()).unwrap();
    assert_eq!(d, Draft { note: Some("Visit".into()), priority: Some("high"), ..Draft::default() });
    assert_eq!((DEFAULT_STATUS, DEFAULT_PRIORITY), ("open", "medium"));
}

#[test]
fn an_edit_needs_nothing() {
    assert_eq!(draft(&body(&json!({})), &UPDATE_KEYS, false, today()), Ok(Draft::default()));
    let d = draft(&body(&json!({"follow_up_date": null})), &UPDATE_KEYS, false, today()).unwrap();
    assert_eq!(d.follow_up_date, Some(None), "null clears the day");
}

#[test]
fn unknown_keys_come_alone_before_any_field() {
    let b = body(&json!({"note": "", "enabler_id": "x", "campus": "y"}));
    assert_eq!(
        errors(draft(&b, &CREATE_KEYS, true, today())),
        json!({"enabler_id": ["Unknown field."], "campus": ["Unknown field."]})
    );
    // The create serializer's read-only fields are its own: accepted and ignored.
    let b = body(&json!({"note": "x", "id": "mine", "enabler_name": "Me", "created_at": "t", "updated_at": "t"}));
    assert_eq!(draft(&b, &CREATE_KEYS, true, today()).unwrap().note.as_deref(), Some("x"));
    // The edit serializer has no read-only field.
    assert_eq!(
        errors(draft(&body(&json!({"id": "n"})), &UPDATE_KEYS, false, today())),
        json!({"id": ["Unknown field."]})
    );
}

#[test]
fn field_errors_come_in_the_serializers_order() {
    let b = body(&json!({"follow_up_date": "2026-12-24", "priority": "urgent", "status": "done", "note": null}));
    assert_eq!(
        errors(draft(&b, &UPDATE_KEYS, false, today())).to_string(),
        json!({
            "note": ["This field may not be null."],
            "status": ["\"done\" is not a valid choice."],
            "priority": ["\"urgent\" is not a valid choice."],
            "follow_up_date": [PAST],
        })
        .to_string()
    );
}

#[test]
fn today_is_not_in_the_past() {
    let d = draft(&body(&json!({"note": "x", "follow_up_date": "2026-12-25"})), &CREATE_KEYS, true, today()).unwrap();
    assert_eq!(d.follow_up_date, Some(Some(today())));
    let e = errors(draft(&body(&json!({"note": "x", "follow_up_date": "25-12-2026"})), &CREATE_KEYS, true, today()));
    assert_eq!(e["follow_up_date"][0], "Date has wrong format. Use one of these formats instead: YYYY-MM-DD.");
}

#[test]
fn a_form_body_reads_an_empty_day_as_null() {
    let mut h = axum::http::HeaderMap::new();
    h.insert(axum::http::header::CONTENT_TYPE, "application/x-www-form-urlencoded".parse().unwrap());
    let b = Body::parse(&h, b"note=Visit&follow_up_date=&status=closed").unwrap();
    let d = draft(&b, &CREATE_KEYS, true, today()).unwrap();
    assert_eq!(
        d,
        Draft { note: Some("Visit".into()), status: Some("closed"), follow_up_date: Some(None), ..Draft::default() }
    );
}

#[test]
fn the_note_limit_counts_bytes_not_characters() {
    assert_eq!(note_text(&json!("x".repeat(NOTE_BYTES))).map(|t| t.len()), Ok(NOTE_BYTES), "the limit itself fits");
    let wide = "é".repeat(NOTE_BYTES / 2 + 1);
    assert!(wide.chars().count() < NOTE_BYTES && wide.len() > NOTE_BYTES);
    assert_eq!(note_text(&json!(wide)), Err(format!("Ensure this field has no more than {NOTE_BYTES} bytes.")));
    assert_eq!(
        note_text(&json!(format!("  {}  ", "x".repeat(NOTE_BYTES)))).map(|t| t.len()),
        Ok(NOTE_BYTES),
        "trimmed first"
    );
    assert_eq!(note_text(&json!("a\0b")), Err("Null characters are not allowed.".into()));
}

#[test]
fn an_edit_sets_only_what_it_sent() {
    let d = Draft { note: Some("n".into()), priority: Some("low"), ..Draft::default() };
    let (sql, args) = d.sets("me");
    assert_eq!(sql, "note = ?, priority = ?, updated_by = ?, updated_at = UTC_TIMESTAMP()");
    assert_eq!(args, [Arg::Str("n".into()), Arg::Str("low".into()), Arg::Str("me".into())]);
    let day = Draft { follow_up_date: Some(Some(today())), ..Draft::default() };
    assert_eq!(day.sets("me").1[0], Arg::MaybeStr(Some("2026-12-25".into())));
    assert_eq!(Draft::default().sets("me").0, "updated_by = ?, updated_at = UTC_TIMESTAMP()");
}

#[test]
fn every_choice_in_any_case_is_stored_lowercase() {
    assert_eq!(choice(&json!("OPEN"), &STATUSES), Ok("open"));
    assert_eq!(choice(&json!("Closed"), &STATUSES), Ok("closed"));
    assert_eq!(choice(&json!("Medium"), &PRIORITIES), Ok("medium"));
    assert_eq!(
        choice(&json!("open"), &PRIORITIES),
        Err("\"open\" is not a valid choice.".into()),
        "each field its set"
    );
    assert_eq!(choice(&json!(""), &PRIORITIES), Err("\"\" is not a valid choice.".into()));
    assert_eq!(choice(&json!(1), &PRIORITIES), Err("\"1\" is not a valid choice.".into()));
}

proptest! {
    /// A value is a choice exactly when it is one of the set, whatever its ASCII case.
    #[test]
    fn choices_fold_case_and_nothing_else(text in "[a-zA-Z ]{0,8}") {
        let got = choice(&json!(text), &PRIORITIES);
        let lower = text.to_ascii_lowercase();
        let want = PRIORITIES.iter().find(|c| **c == lower).copied().ok_or_else(|| format!("\"{text}\" is not a valid choice."));
        prop_assert_eq!(got, want);
    }
}
