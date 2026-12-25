//! The task sheets: `csv/` (the active tasks as a CSV download),
//! `import/` (tasks from an .xlsx workbook) and `base-template/` (the
//! workbook to fill in).

use std::collections::HashMap;
use std::io::{Cursor, Read as _};

use axum::body::Body;
use axum::http::{StatusCode, header};
use calamine::{Reader as _, Xlsx};
use platform::sheet::{Sheet, workbook};
use serde_json::{Value, json};

use super::{Staff, T, cleanup, first};
use crate::common::{Res, multipart, request};

const MARK: &str = "#w4sheet";

/// A workbook of `rows` under the template's headers.
fn book(headers: &[&str], rows: Vec<Vec<Value>>) -> Vec<u8> {
    let mut all = vec![headers.iter().map(|h| json!(h)).collect::<Vec<_>>()];
    all.extend(rows);
    workbook(&[Sheet { name: "Sheet1", rows: all }]).unwrap()
}

async fn upload(s: &Staff, token: &str, field: &str, file: &[u8]) -> Res {
    let (ct, body) = multipart(field, Some("tasks.xlsx"), platform::sheet::XLSX, file);
    let req = request("POST", &format!("{T}/import/"), Some(token)).header(header::CONTENT_TYPE, ct);
    s.t.call(req.body(Body::from(body)).unwrap()).await
}

/// The names every lookup column accepts: one channel, type, level, group
/// and organisation code from the seed.
async fn known(s: &Staff) -> [String; 5] {
    let pool = &s.t.pool;
    [
        first(pool, "SELECT name FROM channel ORDER BY id LIMIT 1").await,
        first(pool, "SELECT title FROM task_type ORDER BY id LIMIT 1").await,
        first(pool, "SELECT name FROM level ORDER BY id LIMIT 1").await,
        first(pool, "SELECT name FROM interest_group ORDER BY id LIMIT 1").await,
        first(pool, "SELECT code FROM organization ORDER BY id LIMIT 1").await,
    ]
}

/// A row in template order.
fn row(tag: &str, title: Value, karma: Value, names: &[String; 5], event: Value) -> Vec<Value> {
    let [channel, kind, level, ig, org] = names.clone().map(Value::from);
    vec![json!(tag), title, json!("About it"), karma, Value::Null, Value::Null, level, channel, kind, ig, org, event]
}

#[tokio::test]
async fn an_import_adds_the_rows_that_pass_and_names_the_rest() {
    let Some(s) = Staff::start(20).await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let names = known(&s).await;
    let headers = tasks::sheets::HEADERS;
    let ok_file = book(&headers, vec![row(&format!("{MARK}-ok"), json!("Good"), json!(10), &names, json!("Top100"))]);
    let learner = upload(&s, &s.plain_token, "task_list", &ok_file).await;
    assert_eq!(learner.status, StatusCode::FORBIDDEN);

    let taken = first(pool, "SELECT hashtag FROM task_list WHERE hashtag <> '' ORDER BY id LIMIT 1").await;
    let mut bad_level = row(&format!("{MARK}-lv"), json!("T"), json!(1), &names, Value::Null);
    bad_level[6] = json!("No such level");
    let mut bad_type = row(&format!("{MARK}-ty"), json!("T"), json!(1), &names, Value::Null);
    bad_type[8] = Value::Null;
    let rows = vec![
        row(&format!("{MARK}-ok"), json!("Good"), json!(10), &names, json!("Top100")),
        row(&format!("{MARK}-OK"), json!("Again"), json!(1), &names, Value::Null),
        row(&taken.to_uppercase(), json!("Taken"), json!(1), &names, Value::Null),
        row("", json!("No tag"), json!(1), &names, Value::Null),
        row(&format!("{MARK}-nt"), json!(""), json!(1), &names, Value::Null),
        row(&format!("{MARK}-ev"), json!("T"), json!(1), &names, json!("Hackathon")),
        bad_level,
        bad_type,
        row(&format!("{MARK}-ka"), json!("T"), json!("lots"), &names, Value::Null),
        row(&format!("{MARK}-k0"), json!("T"), json!(0), &names, Value::Null),
        row(&format!("{MARK}-ti"), json!("x".repeat(76)), json!(1), &names, Value::Null),
    ];
    let res = upload(&s, &s.admin_token, "file", &book(&headers, rows)).await;
    let out = res.ok();
    let [channel, kind, level, ig, org] = names.clone().map(Value::from);
    assert_eq!(
        out["Success"],
        json!([{"hashtag": format!("{MARK}-ok"), "title": "Good", "description": "About it", "karma": 10, "usage_count": 1,
                "variable_karma": false, "level": level, "channel": channel, "type": kind, "ig": ig, "org": org,
                "event": "Top100"}])
    );
    let errors: Vec<&str> = out["Failed"].as_array().unwrap().iter().map(|f| f["error"].as_str().unwrap()).collect();
    assert_eq!(
        errors,
        [
            format!("Duplicate hashtag in excel: {MARK}-OK").as_str(),
            &format!("Duplicate hashtag in database: {}", taken.to_uppercase()),
            "Missing hashtag.",
            "Missing title.",
            "Invalid event: Hackathon",
            "Invalid level: No such level",
            "Invalid task type: None",
            "karma: A valid integer is required.",
            "karma: Ensure this value is greater than or equal to 1.",
            "title: Ensure this field has no more than 75 characters.",
        ]
    );
    assert_eq!(out["Failed"][0]["title"], "Again", "a failed row keeps its cells");
    let stored: (String, String, i32, i32, bool, bool, bool, String, String, Option<String>) = sqlx::query_as(
        "SELECT t.title, t.approval_status, t.karma, t.usage_count, t.variable_karma, t.active, t.is_deleted,
                t.created_by, t.updated_by, t.event
         FROM task_list t WHERE t.hashtag = ?",
    )
    .bind(format!("{MARK}-ok"))
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        stored,
        (
            "Good".into(),
            "approved".into(),
            10,
            1,
            false,
            true,
            false,
            s.admin.id.clone(),
            s.admin.id.clone(),
            Some("Top100".into())
        )
    );
    let links: (String, String, String, String, String) = sqlx::query_as(
        "SELECT c.name, ty.title, l.name, g.name, o.code FROM task_list t JOIN channel c ON c.id = t.channel_id
         JOIN task_type ty ON ty.id = t.type_id JOIN level l ON l.id = t.level_id JOIN interest_group g ON g.id = t.ig_id
         JOIN organization o ON o.id = t.org_id WHERE t.hashtag = ?",
    )
    .bind(format!("{MARK}-ok"))
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!([links.0, links.1, links.2, links.3, links.4], names);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM task_list WHERE hashtag LIKE CONCAT(?, '%')")
        .bind(MARK)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(count, 1, "only the passing row");
    cleanup(pool, MARK).await;
}

#[tokio::test]
async fn an_import_refuses_files_it_cannot_take() {
    let Some(s) = Staff::start(21).await else { return };
    let headers = tasks::sheets::HEADERS;
    let tok = s.admin_token.clone();
    let none = s.t.call(request("POST", &format!("{T}/import/"), Some(&tok)).body(Body::empty()).unwrap()).await;
    none.assert_bad("File not found.");
    upload(&s, &tok, "other", &book(&headers, vec![])).await.assert_bad("File not found.");
    upload(&s, &tok, "file", b"not a workbook").await.assert_bad("The file is not a readable .xlsx workbook.");
    upload(&s, &tok, "file", &book(&[], vec![])).await.assert_bad("Empty csv file.");
    let header_only = upload(&s, &tok, "file", &book(&headers, vec![])).await;
    assert_eq!(header_only.ok(), &json!({"Success": [], "Failed": []}), "row 1 is the headers, as in Django");
    upload(&s, &tok, "file", &book(&headers[1..], vec![vec![json!("x")]]))
        .await
        .assert_bad("hashtag does not exist in the file.");
    let many: Vec<Vec<Value>> = (0..=5000).map(|i| vec![json!(format!("{MARK}-{i}"))]).collect();
    upload(&s, &tok, "file", &book(&headers, many)).await.assert_bad("File has too many rows (max 5000).");
    upload(&s, &tok, "file", &vec![b'x'; 5 * 1024 * 1024 + 1]).await.assert_bad("A file may hold at most 5 MiB.");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM task_list WHERE hashtag LIKE CONCAT(?, '%')")
        .bind(MARK)
        .fetch_one(&s.t.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(s.t.get(&format!("{T}/import/"), Some(&tok)).await.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn the_csv_lists_active_tasks_like_the_staff_list() {
    let Some(s) = Staff::start(22).await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let names = known(&s).await;
    let rows = (0..3)
        .map(|i| row(&format!("{MARK}-c{i}"), json!(format!("Csv, \"{i}\"")), json!(5), &names, Value::Null))
        .collect();
    upload(&s, &s.admin_token, "file", &book(&tasks::sheets::HEADERS, rows)).await.ok();
    sqlx::query("UPDATE task_list SET active = 0 WHERE hashtag = ?")
        .bind(format!("{MARK}-c2"))
        .execute(pool)
        .await
        .unwrap();
    let path = format!("{T}/csv/?search={}", MARK.replace('#', "%23"));
    assert_eq!(s.t.get(&path, Some(&s.plain_token)).await.status, StatusCode::FORBIDDEN);
    let res = s.t.get(&path, Some(&s.admin_token)).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-disposition"], "attachment; filename=\"Task List.csv\"");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    let listed =
        s.t.get(&format!("{T}/active/?search={}&perPage=50", MARK.replace('#', "%23")), Some(&s.admin_token)).await;
    let mut items: Vec<Value> = listed.ok()["data"].as_array().unwrap().clone();
    items.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let header = platform::csv_export::line(&tasks::sheets::export::HEADER.map(str::to_owned));
    let body: String = tasks::sheets::export::cells(&items).iter().map(|r| platform::csv_export::line(r)).collect();
    assert_eq!(items.len(), 2, "the inactive task is left out");
    assert_eq!(text, format!("{header}{body}"), "by id, the list's cells");
    let all = s.t.get(&format!("{T}/csv/"), Some(&s.admin_token)).await;
    let active: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM task_list WHERE is_deleted = 0 AND active = 1")
        .fetch_one(pool)
        .await
        .unwrap();
    if active <= tasks::sheets::export::MAX_ROWS {
        assert_eq!(all.status, StatusCode::OK);
    } else {
        all.assert_bad(&tasks::sheets::export::too_many(active).unwrap());
    }
    cleanup(pool, MARK).await;
}

#[tokio::test]
async fn the_base_template_names_every_choice() {
    let Some(s) = Staff::start(23).await else { return };
    let pool = &s.t.pool;
    let path = format!("{T}/base-template/");
    assert_eq!(s.t.get(&path, Some(&s.plain_token)).await.status, StatusCode::FORBIDDEN);
    let res = s.t.get(&path, Some(&s.admin_token)).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-type"], platform::sheet::XLSX);
    assert_eq!(res.headers["content-disposition"], "attachment; filename=\"task_base_template.xlsx\"");
    let mut book: Xlsx<_> = calamine::open_workbook_from_rs(Cursor::new(res.bytes.to_vec())).unwrap();
    assert_eq!(book.sheet_names(), ["Sheet1", "Data Definitions"]);
    let text = |c: &calamine::Data| c.to_string();
    let first_sheet: Vec<Vec<String>> =
        book.worksheet_range("Sheet1").unwrap().rows().map(|r| r.iter().map(text).collect()).collect();
    assert_eq!(first_sheet, [tasks::sheets::HEADERS.map(str::to_owned).to_vec()]);
    let defined: Vec<Vec<String>> =
        book.worksheet_range("Data Definitions").unwrap().rows().map(|r| r.iter().map(text).collect()).collect();
    assert_eq!(defined[0], tasks::sheets::DEFINED.map(str::to_owned).to_vec());
    let mut columns: HashMap<usize, Vec<String>> = HashMap::new();
    for r in &defined[1..] {
        for (i, c) in r.iter().enumerate() {
            if !c.is_empty() {
                columns.entry(i).or_default().push(c.clone());
            }
        }
    }
    for (i, sql) in [
        "SELECT name FROM level ORDER BY level_order, id",
        "SELECT name FROM channel ORDER BY id",
        "SELECT title FROM task_type ORDER BY id",
        "SELECT name FROM interest_group ORDER BY id",
        "SELECT code FROM organization ORDER BY id",
    ]
    .into_iter()
    .enumerate()
    {
        let want: Vec<String> = sqlx::query_scalar(sql).fetch_all(pool).await.unwrap();
        let want: Vec<String> = want.into_iter().filter(|v| !v.is_empty()).collect();
        assert_eq!(columns.remove(&i).unwrap_or_default(), want, "{sql}");
    }
    assert_eq!(columns.remove(&5).unwrap(), ["LearningFest", "Top100"]);
}
