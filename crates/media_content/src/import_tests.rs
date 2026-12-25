use super::*;

fn row(cells: &[(&str, &str)], rest: Option<&[&str]>) -> Row {
    Row {
        cells: cells.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
        rest: rest.map(|r| r.iter().map(|s| (*s).to_owned()).collect()),
    }
}

fn groups() -> HashMap<String, String> {
    HashMap::from([("web".to_owned(), "g-web".to_owned()), ("ai and ml".to_owned(), "g-ai".to_owned())])
}

#[test]
fn rows_drop_blank_cells_and_the_content_type() {
    let r = row(&[("content_type", "salt_mango_tree"), ("title", "T"), ("campus", " "), ("zone", "")], None);
    let (show, data) = row_data(&r, Some(Show::SaltMangoTree), "salt_mango_tree", &groups()).unwrap();
    assert_eq!(show, Show::SaltMangoTree);
    assert_eq!(Value::Object(data), json!({"topic": "T"}), "an episode's title is its topic");
    let r = row(&[("title", "T"), ("topic", "P")], None);
    let (_, data) = row_data(&r, Some(Show::InspirationStation), "", &groups()).unwrap();
    assert_eq!(Value::Object(data), json!({"title": "T", "topic": "P"}), "both sent: the title stays, to be refused");
    let r = row(&[("topic", "P")], Some(&["x"]));
    let (_, data) = row_data(&r, Some(Show::OfficeHours), "", &groups()).unwrap();
    assert_eq!(Value::Object(data), json!({"title": "P", "null": ["x"]}));
}

#[test]
fn office_hours_name_their_groups_without_regard_to_case() {
    let r = row(&[("interest_groups", " WEB , Ai And ML ,web,")], None);
    let (_, data) = row_data(&r, Some(Show::OfficeHours), "office_hours", &groups()).unwrap();
    assert_eq!(data["interest_groups"], json!(["g-web", "g-ai", "g-web"]));
    let r = row(&[("interest_groups", "Web, Design, Music")], None);
    let reason = row_data(&r, Some(Show::OfficeHours), "office_hours", &groups()).unwrap_err();
    assert_eq!(reason, json!("Unknown interest group name(s): Design, Music."));
    let r = row(&[("interest_groups", "Web")], None);
    let (_, data) = row_data(&r, Some(Show::GrabYourSuperpowers), "", &groups()).unwrap();
    assert_eq!(data["interest_groups"], json!("Web"), "left for the serializer to refuse");
}

#[test]
fn an_unknown_content_type_is_named_in_the_failure() {
    let reason = row_data(&row(&[], None), None, "podcast", &groups()).unwrap_err();
    assert!(reason.as_str().unwrap().starts_with("Invalid or missing content_type: 'podcast'. Must be 'office_hours'"));
}

#[test]
fn a_poster_cell_must_be_an_outside_image() {
    let media = MediaStore::new("/srv", "https://api.example");
    let mut data = Map::from_iter([("poster_thumbnail".to_owned(), json!(" https://cdn.example/a.png "))]);
    assert_eq!(poster_url(&media, &mut data).unwrap().as_deref(), Some("https://cdn.example/a.png"));
    assert!(data.is_empty());
    let key = "media_content/posters/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.png";
    for text in [key, "../x.png", "https://user@cdn.example/a.png"] {
        let mut data = Map::from_iter([("poster_thumbnail".to_owned(), json!(text))]);
        let reason = poster_url(&media, &mut data).unwrap_err();
        assert!(reason["poster_thumbnail"][0].as_str().unwrap().starts_with("File "), "{text}: {reason}");
    }
    assert_eq!(poster_url(&media, &mut Map::new()).unwrap(), None);
}

#[test]
fn names_and_types_read_as_django_read_them() {
    assert_eq!(names(" a , ,b,"), ["a", "b"]);
    assert_eq!(names(""), Vec::<String>::new());
    assert_eq!(media_type("application/vnd.ms-excel"), "application/vnd.ms-excel");
    assert_eq!(media_type(""), "");
    assert!(!CSV_TYPES.contains(&media_type("text/plain").as_str()));
    assert_eq!(failed(2, "T", json!("x")), json!({"row": 2, "title": "T", "reason": "x"}));
}
