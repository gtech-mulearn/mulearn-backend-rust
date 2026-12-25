//! The import (`import/`) and its workbook (`base-template/`).

use std::io::Cursor;

use axum::body::Body;
use axum::http::{StatusCode, header};
use calamine::{Data, Reader, Xlsx};
use platform::sheet::{Sheet, XLSX, workbook};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::merges::clean;
use super::{ORG, affiliation, code, drop_marked, mark, place};
use crate::common::{Res, TestApp, admin, multipart, request, someone, token};

const HEAD: [&str; 5] = ["title", "code", "org_type", "affiliation", "district"];

/// A workbook of one sheet holding `rows` under the import headers.
fn book(rows: &[[&str; 5]]) -> Vec<u8> {
    let mut all = vec![HEAD.map(Value::from).to_vec()];
    all.extend(rows.iter().map(|r| r.map(|c| if c.is_empty() { Value::Null } else { Value::from(c) }).to_vec()));
    workbook(&[Sheet { name: "Sheet1", rows: all }]).unwrap()
}

async fn upload(t: &TestApp, tok: &str, field: &str, bytes: &[u8]) -> Res {
    let (content_type, body) = multipart(field, Some("orgs.xlsx"), XLSX, bytes);
    let req = request("POST", &format!("{ORG}/import/"), Some(tok)).header(header::CONTENT_TYPE, content_type);
    t.call(req.body(Body::from(body)).unwrap()).await
}

/// `(title, org_type, affiliation_id, district_id, has a college row)` of
/// the organisations titled `mark...`, by title.
async fn made(pool: &MySqlPool, mark: &str) -> Vec<(String, String, Option<String>, Option<String>, i64)> {
    sqlx::query_as(
        "SELECT o.title, o.org_type, o.affiliation_id, o.district_id,
                (SELECT COUNT(*) FROM college c WHERE c.org_id = o.id)
           FROM organization o WHERE o.title LIKE ? ORDER BY o.title",
    )
    .bind(format!("{mark}%"))
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn made_ids(pool: &MySqlPool, mark: &str) -> Vec<String> {
    let sql = "SELECT id FROM organization WHERE title LIKE ? ORDER BY title";
    sqlx::query_scalar(sql).bind(format!("{mark}%")).fetch_all(pool).await.unwrap()
}

#[tokio::test]
async fn an_import_creates_every_valid_row_as_a_create_does_and_lists_the_rest() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let aff = affiliation(&t.pool, &format!("{m} aff"), &by).await;
    let [(district, district_name), ..] = place(&t.pool, 0).await;
    let (c3, c4, c5) = (code(), code(), code());
    // Letters, so the upper case differs.
    let (c1, c2) = (format!("ab{}", &code()[2..]), format!("cd{}", &code()[2..]));
    let (college, club, school) = (format!("{m} college"), format!("{m} club"), format!("{m} school"));
    let shouted = district_name.to_uppercase();
    let bytes = book(&[
        [&college, &c1, "college", &format!("{m} AFF"), &shouted],
        [&club, &c2.to_uppercase(), "Community", "", &district_name],
        ["", "", "", "", ""],
        [&school, &c3, "School", &format!("{m} aff"), &district_name],
        ["", &c4, "School", "", &district_name],
        [&college.to_uppercase(), &c4, "School", "", &district_name],
        [&format!("{m} x"), &c1.to_uppercase(), "School", "", &district_name],
        [&format!("{m} y"), &c4, "Club", "", &district_name],
        [&format!("{m} z"), &c5, "College", "", &district_name],
    ]);
    let res = upload(&t, &tok, "organisation_list", &bytes).await;
    let success = json!([
        {"title": college, "code": c1, "org_type": "College", "affiliation": format!("{m} aff"), "district": district_name},
        {"title": club, "code": c2.to_uppercase(), "org_type": "Community", "affiliation": null, "district": district_name},
        {"title": school, "code": c3, "org_type": "School", "affiliation": null, "district": district_name},
    ]);
    let row = |title: &str, code: &str, kind: &str, error: String| {
        json!({"title": if title.is_empty() { Value::Null } else { json!(title) }, "code": code, "org_type": kind,
               "affiliation": null, "district": district_name, "error": error})
    };
    let mut failed = vec![
        row("", &c4, "School", "Missing title.".into()),
        row(&college.to_uppercase(), &c4, "School", format!("Duplicate title in excel: {}", college.to_uppercase())),
        row(&format!("{m} x"), &c1.to_uppercase(), "School", format!("Duplicate code in excel: {}", c1.to_uppercase())),
    ];
    let mut bad_type = row(&format!("{m} y"), &c4, "Club", "Invalid org_type: Club".into());
    let mut no_affiliation = row(&format!("{m} z"), &c5, "College", "Invalid organization affiliation".into());
    for r in [&mut bad_type, &mut no_affiliation] {
        let o = r.as_object_mut().unwrap();
        o.shift_remove("affiliation");
        o.shift_remove("district");
    }
    failed.extend([bad_type, no_affiliation]);
    assert_eq!(res.ok(), &json!({"Success": success, "Failed": failed}), "{}", res.json);
    let made = made(&t.pool, &m).await;
    assert_eq!(
        made,
        [
            (club.clone(), "Community".into(), None, Some(district.clone()), 0),
            (college.clone(), "College".into(), Some(aff.clone()), Some(district.clone()), 1),
            (school.clone(), "School".into(), None, Some(district.clone()), 0),
        ],
        "canonical types, a College with its college row (W3-ORG-10)"
    );
    let ids = made_ids(&t.pool, &m).await;
    for id in &ids {
        let audit = super::audits(&t.pool, "organization", id).await;
        assert_eq!((audit.len(), audit[0].0.as_str(), audit[0].1.as_str()), (1, "ORG_IMPORT", by.id.as_str()));
    }
    t.upstream.wait_for_hook(&format!("community<|=|>create<|=|>{club}")).await;
    let hooks: Vec<String> = t.upstream.hooks.lock().unwrap().iter().filter(|h| h.contains(&m)).cloned().collect();
    assert_eq!(hooks, [format!("community<|=|>create<|=|>{club}")], "only the community is announced");

    let again = upload(&t, &tok, "organisation_list", &book(&[[&club, &code(), "School", "", &district_name]])).await;
    assert_eq!(again.ok()["Failed"][0]["error"], json!(format!("Duplicate title in database: {club}")));
    let again =
        upload(&t, &tok, "organisation_list", &book(&[[&format!("{m} w"), &c2, "School", "", &district_name]])).await;
    assert_eq!(again.ok()["Failed"][0]["error"], json!(format!("Duplicate code in database: {c2}")));
    assert_eq!(made_ids(&t.pool, &m).await.len(), 3);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    clean(&t.pool, &refs).await;
    drop_marked(&t.pool, &m, &[]).await;
}

#[tokio::test]
async fn an_import_refuses_what_it_cannot_take_and_writes_nothing() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let [(_, district), ..] = place(&t.pool, 0).await;
    let (title, c) = (format!("{m} a"), code());
    let one = [title.as_str(), c.as_str(), "School", "", district.as_str()];
    upload(&t, &tok, "other", &book(&[one])).await.assert_bad("File not found.");
    t.json("POST", &format!("{ORG}/import/"), Some(&tok), &json!({})).await.assert_bad("File not found.");
    upload(&t, &tok, "organisation_list", b"not a workbook")
        .await
        .assert_bad("The file is not a readable .xlsx workbook.");
    let empty = workbook(&[Sheet { name: "Sheet1", rows: vec![] }]).unwrap();
    upload(&t, &tok, "organisation_list", &empty).await.assert_bad("Empty csv file.");
    let no_district =
        workbook(&[Sheet { name: "S", rows: vec![HEAD[..4].iter().map(|h| json!(h)).collect()] }]).unwrap();
    upload(&t, &tok, "organisation_list", &no_district).await.assert_bad("district does not exist in the file.");
    let mut many = vec![HEAD.map(Value::from).to_vec()];
    many.extend((0..=5000).map(|i| vec![json!(format!("{m} {i}"))]));
    let many = workbook(&[Sheet { name: "S", rows: many }]).unwrap();
    upload(&t, &tok, "organisation_list", &many).await.assert_bad("A file may hold at most 5000 rows.");
    let mut big = book(&[one]);
    big.resize(5 * 1024 * 1024 + 1, 0);
    upload(&t, &tok, "organisation_list", &big).await.assert_bad("A file may hold at most 5 MiB.");
    big.resize(6 * 1024 * 1024, 0);
    upload(&t, &tok, "organisation_list", &big).await.assert_bad("A file may hold at most 5 MiB.");
    let res = upload(&t, &token(&someone(&t.pool).await), "organisation_list", &book(&[one])).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(made_ids(&t.pool, &m).await, Vec::<String>::new());
}

/// Every cell of sheet `name`, as text, by row.
fn cells(book: &mut Xlsx<Cursor<Vec<u8>>>, name: &str) -> Vec<Vec<String>> {
    let range = book.worksheet_range(name).unwrap();
    range
        .rows()
        .map(|r| r.iter().map(|c| if *c == Data::Empty { String::new() } else { c.to_string() }).collect())
        .collect()
}

#[tokio::test]
async fn the_template_holds_the_headers_and_every_name_for_admins() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let m = mark();
    // Ids ascend b, a, c: neither title order matches the id order.
    let base = &uuid::Uuid::new_v4().to_string()[..35];
    for (n, title) in [(1, "b"), (2, "a"), (3, "c")] {
        sqlx::query(
            "INSERT INTO org_affiliation (id, title, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(format!("{base}{n}"))
        .bind(format!("{m} {title}"))
        .bind(&by.id)
        .bind(&by.id)
        .execute(&t.pool)
        .await
        .unwrap();
    }
    let res = t.get(&format!("{ORG}/base-template/"), Some(&token(&by))).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_TYPE], XLSX);
    assert_eq!(res.headers[header::CONTENT_DISPOSITION], "attachment; filename=\"organisation_base_template.xlsx\"");
    let mut book = Xlsx::new(Cursor::new(res.bytes.to_vec())).unwrap();
    assert_eq!(book.sheet_names(), ["Sheet1", "Data Definitions"]);
    assert_eq!(cells(&mut book, "Sheet1"), [HEAD.map(str::to_owned).to_vec()]);
    // Rows other tests add while this one runs are left out of the comparison.
    let lasting =
        |titles: Vec<String>| -> Vec<String> { titles.into_iter().filter(|t| !t.starts_with("W3A")).collect() };
    let affiliations: Vec<String> =
        sqlx::query_scalar("SELECT title FROM org_affiliation ORDER BY id").fetch_all(&t.pool).await.unwrap();
    let districts: Vec<String> =
        sqlx::query_scalar("SELECT name FROM district ORDER BY id").fetch_all(&t.pool).await.unwrap();
    let defined = cells(&mut book, "Data Definitions");
    assert_eq!(defined[0], ["org_type", "affiliation", "district"]);
    let column = |i: usize| -> Vec<String> {
        defined[1..].iter().map(|r| r.get(i).cloned().unwrap_or_default()).filter(|c| !c.is_empty()).collect()
    };
    assert_eq!(column(0), ["College", "Company", "Community", "School"]);
    let ours: Vec<String> = column(1).into_iter().filter(|t| t.starts_with(&m)).collect();
    assert_eq!(ours, [format!("{m} b"), format!("{m} a"), format!("{m} c")], "affiliations in id order");
    assert_eq!(lasting(column(1)), lasting(affiliations));
    assert_eq!(column(2), districts);
    assert_eq!(defined.len() - 1, [4, column(1).len(), districts.len()].into_iter().max().unwrap());
    let res = t.get(&format!("{ORG}/base-template/"), Some(&token(&someone(&t.pool).await))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "Admins only (W3-ORG-18)");
    drop_marked(&t.pool, &m, &[]).await;
}
