use super::*;
use chrono::NaiveDate;
use platform::envelope::ApiError;
use proptest::prelude::*;

fn now() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(10, 0, 0).unwrap()
}

fn body(v: &Value) -> Body {
    let Value::Object(map) = v.clone() else { panic!("an object") };
    Body::from_json(map)
}

fn message(e: ApiError) -> Value {
    match e {
        ApiError::BadRequest { message, .. } => {
            assert!(message.general.is_empty(), "the errors go in `message`, not `general`");
            Value::Object(message.extra)
        }
        other => panic!("{other:?}"),
    }
}

fn good() -> Value {
    json!({"title": "Clean water", "description": "Build a sensor that reads water quality.", "category": "IoT"})
}

#[test]
fn a_create_needs_the_text_fields_and_checks_their_lengths() {
    let e = message(read(&body(&json!({})), false, false, now()).unwrap_err());
    assert_eq!(
        e,
        json!({"title": ["This field is required."], "description": ["This field is required."],
               "category": ["This field is required."]})
    );
    let short = json!({"title": "abcd", "description": "too short", "category": ""});
    assert_eq!(
        message(read(&body(&short), false, false, now()).unwrap_err()),
        json!({"title": ["Ensure this field has at least 5 characters."],
               "description": ["Ensure this field has at least 20 characters."],
               "category": ["This field may not be blank."]})
    );
    let f = read(&body(&good()), false, false, now()).unwrap();
    assert_eq!(f.title.as_deref(), Some("Clean water"));
    assert_eq!((f.skills, f.deadline, f.muid, f.company_id), (None, Deadline::Keep, None, LinkField::Left));
}

#[test]
fn an_edit_takes_any_subset() {
    let f = read(&body(&json!({"deadline": null})), false, true, now()).unwrap();
    assert_eq!(f.deadline, Deadline::Clear);
    assert!(f.edits_content());
    let f = read(&body(&json!({})), true, true, now()).unwrap();
    assert!(!f.edits_content());
    assert_eq!(f.muid, None);
}

#[test]
fn unknown_and_admin_only_keys_are_refused_on_the_company_side() {
    let e = message(read(&body(&json!({"muid": "x"})), false, true, now()).unwrap_err());
    assert_eq!(e, json!({"muid": ["Unknown field."]}));
    let e = message(read(&body(&json!({"status": "Published"})), true, true, now()).unwrap_err());
    assert_eq!(e, json!({"status": ["Unknown field."]}));
}

#[test]
fn skills_are_cleaned_and_capped() {
    let f = read(&body(&json!({"skills": [" Rust ", "rust", "Go"]})), false, true, now()).unwrap();
    assert_eq!(f.skills, Some(vec!["Rust".to_owned(), "Go".to_owned()]));
    let e = message(read(&body(&json!({"skills": ["a", ""]})), false, true, now()).unwrap_err());
    assert_eq!(e, json!({"skills": {"1": ["This field may not be blank."]}}));
    let e = message(read(&body(&json!({"skills": "Rust"})), false, true, now()).unwrap_err());
    assert_eq!(e, json!({"skills": ["Expected a list of items but got type \"str\"."]}));
    let many: Vec<String> = (0..16).map(|i| format!("s{i}")).collect();
    let e = message(read(&body(&json!({"skills": many})), false, true, now()).unwrap_err());
    assert_eq!(e, json!({"skills": ["At most 15 skills are allowed."]}));
}

#[test]
fn a_deadline_must_be_ahead() {
    let e = message(read(&body(&json!({"deadline": "2026-12-25T10:00:00Z"})), false, true, now()).unwrap_err());
    assert_eq!(e, json!({"deadline": ["Deadline must be in the future."]}));
    let f = read(&body(&json!({"deadline": "2026-12-25T10:00:01Z"})), false, true, now()).unwrap();
    assert_eq!(f.deadline, Deadline::At(now() + chrono::Duration::seconds(1)));
    assert!(read(&body(&json!({"deadline": ""})), false, true, now()).is_err());
}

#[test]
fn the_admin_links_blank_null_or_one_id() {
    let f = read(&body(&json!({"muid": null, "company_id": " ", "community_id": null})), true, true, now()).unwrap();
    assert_eq!((f.muid.as_deref(), f.company_id, f.community_id), (Some(""), LinkField::Blank, LinkField::Null));
    let f = read(&body(&json!({"company_id": " c1 "})), true, true, now()).unwrap();
    assert_eq!(f.company_id, LinkField::Id("c1".into()));
    let both = json!({"company_id": "c", "community_id": "o"});
    assert_eq!(
        message(read(&body(&both), true, true, now()).unwrap_err()),
        json!({"non_field_errors": ["Send either company_id or community_id, not both."]})
    );
    let long = json!({"company_id": "x".repeat(37)});
    assert_eq!(
        message(read(&body(&long), true, true, now()).unwrap_err()),
        json!({"company_id": ["Ensure this field has no more than 36 characters."]})
    );
}

#[test]
fn interactions_take_trying_only() {
    assert!(interaction(&body(&json!({}))).is_ok());
    assert!(interaction(&body(&json!({"status": "Trying"}))).is_ok());
    assert_eq!(
        message(interaction(&body(&json!({"status": "Submitted"}))).unwrap_err()),
        json!({"status": ["\"Submitted\" is not a valid choice."]})
    );
    assert_eq!(message(interaction(&body(&json!({"status": null}))).unwrap_err()), json!({"status": [NULL]}));
    assert_eq!(message(interaction(&body(&json!({"x": 1}))).unwrap_err()), json!({"x": ["Unknown field."]}));
}

#[test]
fn submissions_need_a_safe_link() {
    assert_eq!(
        submission(&body(&json!({"submission_url": " https://github.com/a/b "}))).unwrap(),
        "https://github.com/a/b"
    );
    assert_eq!(
        message(submission(&body(&json!({}))).unwrap_err()),
        json!({"submission_url": ["This field is required."]})
    );
    assert_eq!(
        message(submission(&body(&json!({"submission_url": "http://github.com/a"}))).unwrap_err()),
        json!({"submission_url": ["Enter a full link starting with https:// (e.g. https://github.com/you/project)."]})
    );
    let long = format!("https://github.com/{}", "a".repeat(490));
    assert_eq!(
        message(submission(&body(&json!({"submission_url": long}))).unwrap_err()),
        json!({"submission_url": ["Ensure this field has no more than 500 characters."]})
    );
}

proptest! {
    #[test]
    fn cleaned_skills_are_unique_ignoring_case(skills in proptest::collection::vec("[a-cA-C ]{0,4}", 0..12)) {
        let cleaned = clean_skills(skills).unwrap();
        let folded: Vec<String> = cleaned.iter().map(|s| s.to_lowercase()).collect();
        let mut unique = folded.clone();
        unique.sort();
        unique.dedup();
        prop_assert_eq!(unique.len(), folded.len());
        prop_assert!(cleaned.iter().all(|s| !s.is_empty() && s.trim() == s));
    }
}
