use serde_json::json;

use super::*;

#[test]
fn people_lists_are_lists_or_strings_holding_one() {
    assert_eq!(people_items(&json!([{"muid": "a"}])), Some(vec![json!({"muid": "a"})]));
    assert_eq!(people_items(&json!(r#"[{"muid": "a"}, "b"]"#)), Some(vec![json!({"muid": "a"}), json!("b")]));
    for none in [json!(null), json!(""), json!([]), json!("not json"), json!({"muid": "a"}), json!("{}"), json!(5)] {
        assert_eq!(people_items(&none), None, "{none}");
    }
}

#[test]
fn an_item_names_a_muid_by_object_or_string() {
    assert_eq!(named(&json!({"muid": "a"})), Some(&json!("a")));
    assert_eq!(named(&json!({"muid": 5})), Some(&json!(5)), "Django checks any truthy value");
    assert_eq!(named(&json!("b")), Some(&json!("b")));
    for none in [json!({"muid": ""}), json!({"muid": null}), json!({"name": "a"}), json!(""), json!(3)] {
        assert_eq!(named(&none), None, "{none}");
    }
    let items = [json!({"muid": "a"}), json!("b"), json!({"muid": "a"}), json!({"muid": 5}), json!("c")];
    assert_eq!(muids(&items), ["a", "b", "c"], "distinct strings, in order");
}

#[test]
fn a_people_list_names_at_most_a_hundred() {
    let items = vec![json!("a"); MAX_PEOPLE];
    assert_eq!(too_long("leads", &items), None);
    let items = vec![json!("a"); MAX_PEOPLE + 1];
    assert_eq!(too_long("mentors", &items).as_deref(), Some("At most 100 people in 'mentors'"));
}

#[test]
fn choices_use_drfs_text() {
    assert_eq!(choice("coder", &CATEGORIES), Ok(()));
    assert_eq!(choice("Coder", &CATEGORIES), Err("\"Coder\" is not a valid choice.".into()));
    assert!(STATUSES.iter().all(|s| choice(s, &STATUSES).is_ok()));
}

#[test]
fn each_form_takes_its_serializers_fields_and_the_images() {
    let manage = Form::Manage.keys();
    let request = Form::Request.keys();
    for key in ["name", "code", "category", "about", "leads", "office_hours", "cover_media_id", "icon_media_id"] {
        assert!(manage.contains(&key) && request.contains(&key), "{key}");
    }
    for key in ["status", "created_by", "updated_by"] {
        assert!(manage.contains(&key) && !request.contains(&key), "{key}");
    }
    assert_eq!(manage.len(), 18, "16 serializer fields and 2 image ids");
    assert_eq!(request.len(), 15, "13 serializer fields and 2 image ids");
}

#[test]
fn refusals_take_each_views_shape() {
    let mut e = Errors::default();
    e.add("name", REQUIRED);
    let general = Bad::Fields(e).into_error(true);
    assert!(matches!(&general, ApiError::BadRequest { message, .. } if message.general[0]["name"][0] == REQUIRED));
    let mut e = Errors::default();
    e.add("name", REQUIRED);
    let fields = Bad::Fields(e).into_error(false);
    assert!(
        matches!(&fields, ApiError::BadRequest { message, .. } if message.general.is_empty() && message.extra["name"][0] == REQUIRED)
    );
    let text = Bad::Text("x".into()).into_error(false);
    assert!(matches!(&text, ApiError::BadRequest { message, .. } if message.general == [json!("x")]));
}
