use std::collections::HashSet;

use axum::http::{HeaderMap, HeaderValue, header};
use serde_json::{Value, json};

use super::*;

/// A pool that never connects: these bodies need no query.
fn pool() -> MySqlPool {
    MySqlPool::connect_lazy("mysql://nobody@127.0.0.1:1/none").unwrap()
}

fn body(v: Value) -> Body {
    let Value::Object(map) = v else { panic!("an object") };
    Body::from_json(map)
}

fn form(text: &str) -> Body {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-www-form-urlencoded"));
    Body::parse(&h, text.as_bytes()).unwrap()
}

async fn check(show: Show, b: &Body, partial: bool, known: &[&str]) -> Result<Fields, Value> {
    let known: HashSet<String> = known.iter().map(|s| (*s).to_owned()).collect();
    read(&pool(), show, b, partial, &known).await.unwrap().map_err(|e| Value::Object(e.0))
}

#[tokio::test]
async fn office_hours_reads_its_fields_and_dedupes_interest_groups() {
    let b = body(json!({
        "title": " Talk ", "date": "27/06/2025", "time": "10:30", "performer": "", "designation": null,
        "description": "About", "link": "https://meet.example/x", "interest_groups": ["g2", "g1", "g2"],
        "poster_thumbnail": "",
    }));
    let f = check(Show::OfficeHours, &b, false, &["g1", "g2"]).await.unwrap();
    assert_eq!(f.title.as_deref(), Some("Talk"));
    assert_eq!(f.date.unwrap().to_string(), "2025-06-27");
    assert_eq!(f.time.unwrap().to_string(), "10:30:00");
    assert_eq!((f.performer, f.designation), (Some(Some(String::new())), Some(None)));
    assert_eq!(f.interest_groups.unwrap(), ["g2", "g1"]);
    assert_eq!(f.link, Some(Some("https://meet.example/x".into())));
}

#[tokio::test]
async fn a_create_lists_missing_fields_in_declaration_order_and_a_patch_skips_them() {
    let e = check(Show::GrabYourSuperpowers, &body(json!({})), false, &[]).await.unwrap_err();
    let keys: Vec<&String> = e.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["title", "date", "time", "campus"]);
    assert_eq!(e["campus"], json!([REQUIRED]));
    let e = check(Show::SaltMangoTree, &body(json!({})), false, &[]).await.unwrap_err();
    assert_eq!(e.as_object().unwrap().keys().collect::<Vec<_>>(), ["topic", "campus", "date", "time"]);
    let e = check(Show::OfficeHours, &body(json!({})), false, &[]).await.unwrap_err();
    assert_eq!(e.as_object().unwrap().keys().collect::<Vec<_>>(), ["title", "date", "time"]);
    assert_eq!(check(Show::OfficeHours, &body(json!({})), true, &[]).await.unwrap(), Fields::default());
}

#[tokio::test]
async fn unknown_fields_fail_alone() {
    let b = body(json!({"title": "", "content_type": "office_hours", "zone": "NORTH"}));
    let e = check(Show::OfficeHours, &b, false, &[]).await.unwrap_err();
    assert_eq!(e, json!({"content_type": ["Unknown field."], "zone": ["Unknown field."]}));
    let e = check(Show::SaltMangoTree, &body(json!({"title": "x"})), true, &[]).await.unwrap_err();
    assert_eq!(e, json!({"title": ["Unknown field."]}));
}

#[tokio::test]
async fn each_field_says_what_drf_says() {
    let b = body(json!({
        "topic": "x".repeat(301), "campus": null, "zone": "west", "date": "27/06/2025", "time": "25:00",
        "link": "javascript:alert(1)",
    }));
    let e = check(Show::InspirationStation, &b, false, &[]).await.unwrap_err();
    assert_eq!(e["topic"], json!(["Ensure this field has no more than 300 characters."]));
    assert_eq!(e["campus"], json!([NULL]));
    assert_eq!(e["zone"], json!(["\"west\" is not a valid choice."]));
    assert_eq!(e["date"], json!([YMD_WRONG]));
    assert_eq!(e["time"], json!([TIME_WRONG]));
    assert_eq!(e["link"], json!([INVALID_URL]));
    let b = body(json!({"title": "t", "date": "2025-06-27", "time": 1030, "interest_groups": "g1"}));
    let e = check(Show::OfficeHours, &b, false, &[]).await.unwrap_err();
    assert_eq!(e["date"], json!([DMY_WRONG]));
    assert_eq!(e["time"], json!([TIME_WRONG]));
    assert_eq!(e["interest_groups"], json!(["Expected a list of items but got type \"str\"."]));
    let b = body(json!({"interest_groups": ["g1", null, ""], "poster_thumbnail": true}));
    let e = check(Show::OfficeHours, &b, true, &["g1"]).await.unwrap_err();
    assert_eq!(e["interest_groups"], json!({"1": [NULL], "2": ["This field may not be blank."]}));
    assert_eq!(e["poster_thumbnail"], json!(["Not a valid string."]));
    let e = check(Show::OfficeHours, &body(json!({"date": ""})), true, &[]).await.unwrap_err();
    assert_eq!(e["date"], json!(["This field may not be blank."]));
}

#[tokio::test]
async fn zones_take_only_the_three_values_and_a_forms_blank_is_null() {
    for (sent, want) in [(json!("NORTH"), Some("NORTH")), (json!("SOUTH"), Some("SOUTH")), (json!(null), None)] {
        let f = check(Show::SaltMangoTree, &body(json!({"zone": sent})), true, &[]).await.unwrap();
        assert_eq!(f.zone, Some(want.map(str::to_owned)));
    }
    for (sent, shown) in [(json!("north"), "north"), (json!(""), ""), (json!(true), "True"), (json!(1), "1")] {
        let e = check(Show::SaltMangoTree, &body(json!({"zone": sent})), true, &[]).await.unwrap_err();
        assert_eq!(e["zone"], json!([not_a_choice(shown)]));
    }
    let f = check(Show::SaltMangoTree, &form("zone=&description="), true, &[]).await.unwrap();
    assert_eq!((f.zone, f.description), (Some(None), Some(Some(String::new()))));
}

async fn ids(b: &Body) -> Option<Vec<String>> {
    check(Show::OfficeHours, b, true, &["a", "b"]).await.unwrap().interest_groups
}

#[tokio::test]
async fn a_forms_interest_groups_are_json_text_one_id_or_repeated_values() {
    assert_eq!(ids(&form("interest_groups=%5B%22a%22%2C%22b%22%5D")).await.unwrap(), ["a", "b"]);
    assert_eq!(ids(&form("interest_groups=+a+")).await.unwrap(), ["a"]);
    assert_eq!(ids(&form("interest_groups=a&interest_groups=b&interest_groups=a")).await.unwrap(), ["a", "b"]);
    assert_eq!(ids(&form("interest_groups=")).await, Some(vec![]));
    assert_eq!(ids(&body(json!({"interest_groups": null}))).await, Some(vec![]));
    let f = check(Show::OfficeHours, &form("interest_groups=%5B1"), true, &["[1"]).await.unwrap();
    assert_eq!(f.interest_groups.unwrap(), ["[1"], "text that is not JSON is one id");
}

#[test]
fn form_lists_follow_querydict_to_plain_dict() {
    let s = |v: &str| Value::String(v.into());
    assert_eq!(form_list(vec![s(" [\"x\"] ")]), json!(["x"]));
    assert_eq!(form_list(vec![s("[broken")]), json!(["[broken"]));
    assert_eq!(form_list(vec![s("  ")]), json!([]));
    assert_eq!(form_list(vec![s("a"), s(" b ")]), json!(["a", " b "]));
    assert_eq!(form_list(vec![s("{\"a\": 1}")]), json!(["{\"a\": 1}"]));
}

#[test]
fn links_report_every_failed_validator() {
    let long = format!("ftp://x.example/{}", "a".repeat(500));
    assert_eq!(link(&json!(long)).unwrap_err().len(), 2);
    assert_eq!(link(&json!(true)), Err(vec!["Not a valid string.".to_owned()]));
    assert_eq!(link(&json!("https://intranet/")), Err(vec![INVALID_URL.to_owned()]));
    assert_eq!(link(&json!("HTTPS://Meet.Example/a?b=1")).unwrap().unwrap(), "HTTPS://Meet.Example/a?b=1");
}
