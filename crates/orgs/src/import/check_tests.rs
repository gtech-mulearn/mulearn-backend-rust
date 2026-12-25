use serde_json::{Value, json};

use super::*;

fn row(v: Value) -> Row {
    match v {
        Value::Object(m) => m,
        _ => unreachable!("rows are objects"),
    }
}

fn known() -> Known {
    Known {
        titles: ["old title".to_owned()].into(),
        codes: ["old".to_owned()].into(),
        affiliations: found(vec![
            ("a1".into(), "KTU".into()),
            ("a2".into(), "Twin".into()),
            ("a3".into(), "TWIN".into()),
        ]),
        districts: found(vec![
            ("d1".into(), "Ernakulam".into()),
            ("d2".into(), "Dup".into()),
            ("d3".into(), "dup".into()),
        ]),
    }
}

fn org(title: &str, code: &str, kind: &str, affiliation: &Value, district: &str) -> Row {
    row(json!({"title": title, "code": code, "org_type": kind, "affiliation": affiliation, "district": district}))
}

fn run(rows: Vec<Row>) -> Checked {
    let known = known();
    let (named, failed) = step_one(rows, &known);
    step_two_all(named, &known, failed)
}

fn errors(c: &Checked) -> Vec<&str> {
    c.failed.iter().map(|f| f["error"].as_str().unwrap()).collect()
}

#[test]
fn a_valid_row_becomes_an_input_and_a_success_row() {
    let c = run(vec![org(" CET ", "cet1", "college", &json!("ktu"), "ERNAKULAM")]);
    assert_eq!(
        c.inputs,
        vec![Input {
            title: "CET".into(),
            code: "cet1".into(),
            kind: OrgType::College,
            affiliation: Some("a1".into()),
            district: "d1".into()
        }]
    );
    assert_eq!(
        c.success,
        vec![
            json!({"title": "CET", "code": "cet1", "org_type": "College", "affiliation": "KTU", "district": "Ernakulam"})
        ]
    );
    assert_eq!(c.failed, Vec::<Value>::new());
}

#[test]
fn step_one_refuses_missing_bad_and_duplicate_titles_and_codes() {
    let c = run(vec![
        org("", "c0", "School", &Value::Null, "Ernakulam"),
        org(&"x".repeat(101), "c1", "School", &Value::Null, "Ernakulam"),
        org("Same", "c2", "School", &Value::Null, "Ernakulam"),
        org("SAME", "c3", "School", &Value::Null, "Ernakulam"),
        org("Old Title", "c4", "School", &Value::Null, "Ernakulam"),
        org("Coded", "", "School", &Value::Null, "Ernakulam"),
        org("Long code", "1234567890123", "School", &Value::Null, "Ernakulam"),
        org("Dup code", "C2", "School", &Value::Null, "Ernakulam"),
        org("In db", "OLD", "School", &Value::Null, "Ernakulam"),
    ]);
    assert_eq!(
        errors(&c),
        [
            "Missing title.",
            "Invalid title: Ensure this field has no more than 100 characters.",
            "Duplicate title in excel: SAME",
            "Duplicate title in database: Old Title",
            "Missing code.",
            "Invalid code: Ensure this field has no more than 12 characters.",
            "Duplicate code in excel: C2",
            "Duplicate code in database: OLD",
        ]
    );
    assert_eq!(c.success.len(), 1);
    assert_eq!(c.failed[0]["district"], json!("Ernakulam"), "a step-one row is listed whole");
}

#[test]
fn a_title_counts_as_seen_even_when_its_code_fails() {
    let c = run(vec![
        org("T", "", "School", &Value::Null, "Ernakulam"),
        org("t", "c", "School", &Value::Null, "Ernakulam"),
    ]);
    assert_eq!(errors(&c), ["Missing code.", "Duplicate title in excel: t"]);
}

#[test]
fn step_two_refuses_unknown_and_ambiguous_places_and_types() {
    let c = run(vec![
        org("A", "a", "College", &json!("Nope"), "Ernakulam"),
        org("B", "b", "College", &json!("twin"), "Ernakulam"),
        org("C", "c", "School", &Value::Null, "Nowhere"),
        org("D", "d", "School", &Value::Null, "DUP"),
        org("E", "e", "Club", &Value::Null, "Ernakulam"),
        org("F", "f", "College", &Value::Null, "Ernakulam"),
        row(json!({"title": "G", "code": "g", "org_type": null, "affiliation": null, "district": null})),
        row(json!({"title": "H", "code": "h", "org_type": null, "affiliation": null, "district": "Ernakulam"})),
    ]);
    assert_eq!(
        errors(&c),
        [
            "Invalid affiliation: Nope",
            "Ambiguous affiliation: twin",
            "Invalid district: Nowhere",
            "Ambiguous district: DUP",
            "Invalid org_type: Club",
            "Invalid organization affiliation",
            "Invalid district: None",
            "Invalid org_type: None",
        ]
    );
    assert_eq!(
        Value::Object(c.failed[0].as_object().unwrap().clone()),
        json!({"title": "A", "code": "a", "org_type": "College", "error": "Invalid affiliation: Nope"})
    );
}

#[test]
fn step_one_failures_come_first() {
    let c =
        run(vec![org("A", "a", "Club", &Value::Null, "Ernakulam"), org("", "b", "School", &Value::Null, "Ernakulam")]);
    assert_eq!(errors(&c), ["Missing title.", "Invalid org_type: Club"]);
}

#[test]
fn only_a_college_keeps_its_affiliation() {
    let c = run(vec![org("S", "s", "school", &json!("KTU"), "Ernakulam")]);
    assert_eq!(c.inputs[0].affiliation, None);
    assert_eq!(c.inputs[0].kind, OrgType::School);
    assert_eq!(c.success[0]["affiliation"], Value::Null);
}

#[test]
fn numbers_are_read_as_text() {
    let c = run(vec![row(
        json!({"title": 2024, "code": 77, "org_type": "Company", "affiliation": null, "district": "Ernakulam"}),
    )]);
    assert_eq!((c.inputs[0].title.as_str(), c.inputs[0].code.as_str()), ("2024", "77"));
}

#[test]
fn the_lookups_read_every_name_once_cleaned() {
    let rows = vec![org(" A ", " a ", "School", &json!("KTU"), "Ernakulam"), org("", "", "School", &Value::Null, "x")];
    assert_eq!(names(&rows), (vec!["A".to_owned()], vec!["a".to_owned()]));
    let (named, _) = step_one(rows, &Known::default());
    assert_eq!(places(&named), (vec!["KTU".to_owned()], vec!["Ernakulam".to_owned()]));
}
