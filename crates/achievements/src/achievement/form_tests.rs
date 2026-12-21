use super::*;
use serde_json::json;

fn body(v: Value) -> Body {
    let Value::Object(map) = v else { panic!("a body is an object") };
    Body::from_json(map)
}

#[test]
fn a_full_body_reads_every_field() {
    let b = body(json!({
        "name": " Level 8 ", "description": "d", "icon": "https://cdn.example/i.png", "has_vc": "True",
        "tags": "[\"x\"]", "type": "badge", "template_id": null, "level_id": "lvl-1", "is_active": false,
    }));
    assert_eq!(
        read(&b, None),
        Ok(Fields {
            name: Some("Level 8".into()),
            description: Some("d".into()),
            icon: Some("https://cdn.example/i.png".into()),
            has_vc: Some(true),
            tags: Some(json!(["x"])),
            kind: Some("badge".into()),
            template_id: Some(None),
            level_id: Some(Some("lvl-1".into())),
        })
    );
    assert_eq!(missing(&b), Vec::<&str>::new());
}

#[test]
fn an_empty_body_sets_nothing_and_misses_every_required_key() {
    assert_eq!(read(&body(json!({})), None), Ok(Fields::default()));
    assert_eq!(missing(&body(json!({"tags": []}))), ["name", "description", "type", "has_vc"]);
}

#[test]
fn levels_clear_when_falsy() {
    for v in [json!(""), json!(null), json!(0), json!(false)] {
        assert_eq!(read(&body(json!({ "level_id": v })), None).map(|f| f.level_id), Ok(Some(None)), "{v}");
    }
}

#[test]
fn icons_are_links_blank_or_kept() {
    let icon = |v: Value, current| read(&body(json!({ "icon": v })), current).map(|f| f.icon);
    assert_eq!(icon(json!(""), None), Ok(Some(String::new())));
    assert_eq!(
        icon(json!("achievements/icons/a.png"), Some("achievements/icons/a.png")),
        Ok(Some("achievements/icons/a.png".into()))
    );
    for bad in ["javascript:alert(1)", "data:image/svg+xml,<svg/>", "achievements/icons/a.png", "//evil.example/x.png"]
    {
        let e = icon(json!(bad), Some("achievements/icons/b.png")).expect_err(bad);
        assert_eq!(Value::Object(e.0), json!({"icon": [INVALID_URL]}), "{bad}");
    }
    let long = format!("https://cdn.example/{}", "a".repeat(81));
    assert_eq!(
        Value::Object(icon(json!(long), None).unwrap_err().0),
        json!({"icon": ["Ensure this field has no more than 100 characters."]})
    );
}

#[test]
fn every_bad_field_is_reported() {
    let e = read(
        &body(json!({
            "name": "n".repeat(76), "description": "", "type": "t".repeat(37), "template_id": "x".repeat(101),
            "has_vc": [], "tags": {"a": 1}, "icon": "ftp://x",
        })),
        None,
    )
    .unwrap_err();
    assert_eq!(
        Value::Object(e.0),
        json!({
            "name": ["Ensure this field has no more than 75 characters."],
            "description": ["This field may not be blank."],
            "type": ["Ensure this field has no more than 36 characters."],
            "template_id": ["Ensure this field has no more than 100 characters."],
            "icon": [INVALID_URL],
            "has_vc": ["Must be a valid boolean."],
            "tags": ["Expected a list of items but got type \"dict\"."],
        })
    );
}
