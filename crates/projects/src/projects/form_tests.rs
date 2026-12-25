//! Unit tests of [`super`]: the project form's fields, links, skills and files.

use super::*;
use serde_json::json;

fn json_body(v: Value) -> Body {
    let Value::Object(map) = v else { panic!("an object") };
    Body::from_json(map)
}

#[test]
fn links_are_type_checked_and_their_urls_must_be_safe() {
    assert_eq!(
        read_links(
            r#"[{"label": "a", "url": "https://a.com", "position": 4}, {"label": "b", "url": "https://b.com"}]"#
        ),
        Ok(vec![
            Link { label: "a".into(), url: "https://a.com".into(), position: 4 },
            Link { label: "b".into(), url: "https://b.com".into(), position: 1 },
        ])
    );
    let e = |t: &str| read_links(t).unwrap_err();
    assert_eq!(e(r#"[{"label": " ", "url": "https://a.com"}]"#), "link.label cannot be empty");
    assert_eq!(e(r#"[{"label": "a", "url": " "}]"#), "link.url cannot be empty");
    assert_eq!(
        e(r#"[{"label": "a", "url": "javascript:alert(1)"}]"#),
        format!("Enter a full link starting with https:// (e.g. {LINK_EXAMPLE}).")
    );
    assert_eq!(
        e(&format!(r#"[{{"label": "{}", "url": "https://a.com"}}]"#, "x".repeat(51))),
        "link.label cannot be longer than 50 characters"
    );
    assert_eq!(
        e(r#"[{"label": "a", "url": "https://a.com", "position": "2"}]"#),
        "link.position must be a whole number"
    );
    assert_eq!(
        e(r#"[{"label": "a", "url": "https://a.com", "position": 3000000000}]"#),
        "link.position must be a whole number"
    );
    assert_eq!(e("[5]"), "each link must have label and url");
    assert_eq!(read_links("[]"), Ok(vec![]));
}

#[test]
fn unknown_skills_are_listed_sorted_as_python_does() {
    let ids = ["b".to_owned(), "A".to_owned(), "c".to_owned()];
    assert_eq!(unknown_skills(&ids, &["c".into(), "a".into()]).as_deref(), Some("unknown skill ids: ['A', 'b']"));
    assert_eq!(unknown_skills(&ids, &ids), None);
}

#[test]
fn fields_read_as_drf_reads_them() {
    let body = json_body(json!({"title": " T ", "status": "draft", "logo": null}));
    assert_eq!(text(&body, "title", &TITLE, true), Ok(Some("T".into())));
    assert_eq!(text(&body, "description", &DESCRIPTION, true), Err(REQUIRED.into()));
    assert_eq!(text(&body, "description", &DESCRIPTION, false), Ok(None));
    assert_eq!(status(&body), Ok(Some("draft".into())));
    assert!(matches!(logo(&body, None), Ok(Logo::Clear)));
    let bad = json_body(json!({"status": "Draft", "logo": "x", "title": ""}));
    assert_eq!(status(&bad), Err("\"Draft\" is not a valid choice.".into()));
    assert_eq!(status(&json_body(json!({"status": null}))), Err(NULL.into()));
    assert_eq!(status(&json_body(json!({"status": 1}))), Err("\"1\" is not a valid choice.".into()));
    assert!(matches!(logo(&bad, None), Err(m) if m.contains("not a file")));
    assert_eq!(text(&bad, "title", &TITLE, false), Err(platform::form::BLANK.into()));
    assert!(matches!(logo(&json_body(json!({})), None), Ok(Logo::Keep)));
}

#[test]
fn logo_files_are_checked_from_their_bytes() {
    let file = |b: &[u8]| Upload { content_type: "image/png".into(), bytes: b.to_vec().into() };
    let empty = json_body(json!({}));
    assert!(matches!(logo(&empty, Some(&file(b"GIF89a"))), Ok(Logo::New(_))));
    assert_eq!(logo(&empty, Some(&file(b""))).unwrap_err(), "The submitted file is empty.");
    assert!(logo(&empty, Some(&file(b"<svg/>"))).unwrap_err().starts_with("Upload a valid image."));
    let mut big = b"GIF89a".to_vec();
    big.resize(MAX_IMAGE + 1, 0);
    assert_eq!(logo(&empty, Some(&file(&big))).unwrap_err(), "Image must be under 5 MB");
    let mut ok = b"GIF89a".to_vec();
    ok.resize(MAX_IMAGE, 0);
    assert!(logo(&empty, Some(&file(&ok))).is_ok());
}

#[test]
fn images_over_the_cap_or_the_size_limits_are_refused() {
    let png = |n: usize| {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        b.resize(n, 0);
        Upload { content_type: String::new(), bytes: b.into() }
    };
    assert_eq!(check_images(&(0..MAX_IMAGES).map(|_| png(MIN_IMAGE)).collect::<Vec<_>>()), Ok(()));
    assert_eq!(check_images(&[png(MIN_IMAGE - 1)]).unwrap_err(), "Image must be at least 1 KB");
    assert_eq!(check_images(&[png(MAX_IMAGE + 1)]).unwrap_err(), "Image must be under 5 MB");
    assert_eq!(check_images(&[png(MAX_IMAGE)]), Ok(()));
}
