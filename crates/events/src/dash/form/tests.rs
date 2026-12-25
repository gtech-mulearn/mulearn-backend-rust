use chrono::NaiveDate;
use serde_json::json;

use super::*;

fn at(day: u32, hour: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 3, day).and_then(|d| d.and_hms_opt(hour, 0, 0)).expect("a time")
}

fn draft(fields: &[(&'static str, Val)]) -> Draft {
    Draft(fields.to_vec())
}

#[test]
fn choices_refuse_null_and_unknown_values_with_drf_texts() {
    assert_eq!(choice(&json!("online"), VENUE_TYPES), Ok(Some("online".into())));
    assert_eq!(choice(&json!(""), VENUE_TYPES), Err("\"\" is not a valid choice.".into()));
    assert_eq!(choice(&json!(true), VENUE_TYPES), Err("\"True\" is not a valid choice.".into()));
    assert_eq!(choice(&json!(null), SCOPES), Err(form::NULL.into()));
}

#[test]
fn an_end_before_the_start_is_refused_by_day_then_by_time() {
    let scope = ("event_scope", Val::Text(Some("coder".into())));
    let d = draft(&[
        ("start_datetime", Val::Time(Some(at(5, 10)))),
        ("end_datetime", Val::Time(Some(at(4, 12)))),
        scope.clone(),
    ]);
    assert_eq!(cross_check(&d, None).map(|e| e.1), Some("End date cannot be before the start date.".into()));
    let d = draft(&[
        ("start_datetime", Val::Time(Some(at(5, 10)))),
        ("end_datetime", Val::Time(Some(at(5, 10)))),
        scope.clone(),
    ]);
    assert_eq!(cross_check(&d, None).map(|e| e.0), Some("end_datetime"));
    let d =
        draft(&[("start_datetime", Val::Time(Some(at(5, 10)))), ("end_datetime", Val::Time(Some(at(5, 11)))), scope]);
    assert_eq!(cross_check(&d, None), None);
}

#[test]
fn event_scope_is_required_on_create_only() {
    let d = draft(&[]);
    assert_eq!(
        cross_check(&d, None),
        Some(("event_scope", "This field is required. Allowed values: maker, coder, manager, creative.".into()))
    );
    let d = draft(&[("event_scope", Val::Text(Some(String::new())))]);
    assert_eq!(cross_check(&d, None).map(|e| e.0), Some("event_scope"));
}

#[test]
fn a_campus_scoped_campus_event_targets_its_own_campus() {
    let base = [
        ("event_scope", Val::Text(Some("coder".into()))),
        ("scope", Val::Text(Some("campus".into()))),
        ("organiser_type", Val::Text(Some("campus".into()))),
        ("organiser_org", Val::Text(Some("c1".into()))),
    ];
    let mut d = draft(&base);
    d.set("scope_org", Val::Text(Some("c2".into())));
    assert_eq!(cross_check(&d, None).map(|e| e.0), Some("scope_org"));
    d.set("scope_org", Val::Text(Some("c1".into())));
    assert_eq!(cross_check(&d, None), None);
    d.set("scope", Val::Text(Some("global".into())));
    d.set("scope_org", Val::Text(None));
    assert_eq!(cross_check(&d, None), None);
}

#[test]
fn draft_set_keeps_the_place_and_remove_drops() {
    let mut d = draft(&[("title", Val::Text(Some("a".into()))), ("scope", Val::Text(None))]);
    d.set("title", Val::Text(Some("b".into())));
    assert_eq!(d.0[0], ("title", Val::Text(Some("b".into()))));
    d.remove("title");
    assert_eq!(d.get("title"), None);
    assert_eq!(Val::Int(Some(1)).text(), None);
}
