use serde_json::json;

use super::*;

fn body(v: Value) -> Body {
    let Value::Object(map) = v else { panic!("a body is an object") };
    Body::from_json(map)
}

fn refusal(v: Value, create: bool) -> Value {
    match parse(&body(v), create) {
        Err(ApiError::BadRequest { message, response }) => {
            assert!(message.general.is_empty(), "the field errors are the message");
            json!({"message": Value::Object(message.extra), "response": *response})
        }
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_create_needs_title_and_description_and_takes_no_other_keys() {
    let got = refusal(json!({}), true);
    assert_eq!(got["message"]["title"], json!(["This field is required."]));
    assert_eq!(got["message"]["description"], json!(["This field is required."]));
    let got = refusal(json!({"title": "t", "id": "x", "is_lead": 1}), true);
    assert_eq!(got["message"], json!({"id": ["Unknown field."], "is_lead": ["Unknown field."]}), "keys first");
    let ok = parse(
        &body(json!({"title": " T ", "description": "d", "ig": "x", "created_by": "y", "updated_by": "z"})),
        true,
    );
    assert_eq!(ok.unwrap(), Draft { title: Some("T".into()), description: Some("d".into()), ..Draft::default() });
    assert_eq!(parse(&body(json!({})), false).unwrap(), Draft::default(), "an edit sends what it changes");
}

#[test]
fn fields_are_checked_as_drf_does() {
    let got = refusal(json!({"title": "x".repeat(201), "description": " "}), false);
    assert_eq!(got["message"]["title"], json!(["Ensure this field has no more than 200 characters."]));
    assert_eq!(got["message"]["description"], json!(["This field may not be blank."]));
    let got = refusal(json!({"team": "a", "links": [1, {}]}), false);
    assert_eq!(got["message"]["team"], json!(["Expected a list of items but got type \"str\"."]));
    assert_eq!(got["message"]["links"], json!({"0": ["Expected a dictionary of items but got type \"int\"."]}));
    let got = refusal(json!({"team": null}), false);
    assert_eq!(got["message"]["team"], json!(["This field may not be null."]));
}

#[test]
fn the_team_stops_at_a_member_without_a_muid_and_skips_repeats() {
    let d = parse(
        &body(
            json!({"team": [{"muid": "a", "is_lead": 1}, {"muid": "a"}, {"muid": 5}, {"is_lead": true}, {"muid": "b"}]}),
        ),
        false,
    );
    let member = |muid: &str, is_lead| Some(Member { muid: muid.into(), is_lead });
    assert_eq!(d.unwrap().team, Some(vec![member("a", true), member("5", false), None]));
    assert_eq!(parse(&body(json!({"team": []})), false).unwrap().team, Some(vec![]));
}

#[test]
fn links_are_checked_in_order() {
    assert_eq!(links(&[json!({"label": "a"})]), Err(NO_LINK.to_owned()));
    assert_eq!(links(&[json!({"label": 5, "url": "https://x.org"})]), Err(NO_LINK.to_owned()), "not text (W2-IGA-59)");
    assert_eq!(links(&[json!({"label": "", "url": "https://x.org"})]), Err(NO_LINK.to_owned()));
    let long = "l".repeat(51);
    assert_eq!(
        links(&[json!({"label": long, "url": "https://x.org"})]),
        Err(format!("Link label '{long}' exceeds 50 characters."))
    );
    assert!(links(&[json!({"label": "l".repeat(50), "url": "https://x.org"})]).is_ok());
    let far = format!("https://x.org/{}", "p".repeat(487));
    assert_eq!(links(&[json!({"label": "a", "url": far})]), Err("Link url for 'a' exceeds 500 characters.".into()));
    let fits = format!("https://x.org/{}", "p".repeat(486));
    assert!(links(&[json!({"label": "a", "url": fits})]).is_ok());
    let bad = [json!({"label": "a", "url": "https://x.org"}), json!({"label": "b", "url": "javascript:x"})];
    assert_eq!(links(&bad), Err("'javascript:x' is not a valid URL.".into()));
    let ok = parse(&body(json!({"links": [{"label": "Repo", "url": "https://github.com/x"}]})), false).unwrap();
    assert_eq!(links(&ok.links.unwrap()), Ok(vec![Link { label: "Repo".into(), url: "https://github.com/x".into() }]));
}
