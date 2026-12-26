//! `import/`: per-row outcomes, one transaction, the mails after it.

use platform::sheet::{Sheet, workbook};
use serde_json::{Value, json};

use super::{ADMIN, Crew, HOLDER, MAIL, OTHER, op, upload};
use crate::common::wait_for_worker_job;
use crate::openapi::conforms;
use vouchers::form::{DUPLICATE, SELF_ISSUE};
use vouchers::import::HEADERS;

/// A workbook whose first sheet holds `rows`.
fn sheet(rows: Vec<Vec<Value>>) -> Vec<u8> {
    workbook(&[Sheet { name: "Sheet1", rows }]).unwrap()
}

/// The header row, then `rows`.
fn file(rows: &[Vec<Value>]) -> Vec<u8> {
    let mut all = vec![HEADERS.iter().map(|h| json!(h)).collect::<Vec<_>>()];
    all.extend(rows.iter().cloned());
    sheet(all)
}

#[tokio::test]
async fn an_import_issues_the_good_rows_and_reports_the_others() {
    let Some(c) = Crew::start().await else { return };
    let (_, tag) = c.task("i", false).await;
    let (_, gone) = c.task("g", true).await;
    let held = c.create(OTHER, &tag, "May", "W2").await;
    let (h, o) = (c.muid(HOLDER), c.muid(OTHER));
    let rows = [
        vec![json!(h), json!(10), json!(tag), json!("May"), json!("W1"), json!("d"), json!("e")],
        vec![json!(h), json!(11), json!(tag.to_uppercase()), json!("May"), json!("W1"), Value::Null, Value::Null],
        vec![json!("nobody"), json!(5), json!(tag), json!("May"), Value::Null, Value::Null, Value::Null],
        vec![json!(c.muid(ADMIN)), json!(5), json!(tag), json!("May"), Value::Null, Value::Null, Value::Null],
        vec![json!(h), json!(5), json!(gone), json!("May"), Value::Null, Value::Null, Value::Null],
        vec![json!(h), json!(0), json!(tag), json!("May"), Value::Null, Value::Null, Value::Null],
        vec![json!(h), json!(5), json!(tag), Value::Null, Value::Null, Value::Null, Value::Null],
        vec![json!(o), json!(5), json!(tag), json!("May"), json!("W2"), Value::Null, Value::Null],
        vec![json!(o), json!(12), json!(tag), json!("June"), Value::Null, json!(""), json!("x".repeat(51))],
        vec![json!(o), json!(13), json!(tag), json!("June"), Value::Null, Value::Null, Value::Null],
    ];
    let res = upload(&c, ADMIN, "voucher_log", &file(&rows)).await;
    conforms("POST", &op("import/"), &res);
    let body = res.ok();
    let errors: Vec<&str> = body["Failed"].as_array().unwrap().iter().map(|f| f["error"].as_str().unwrap()).collect();
    let shown_gone = format!("Invalid task hashtag: {gone}");
    assert_eq!(
        errors,
        [
            "Duplicate row in the file.",
            "Invalid muid: nobody",
            SELF_ISSUE,
            shown_gone.as_str(),
            "Karma cannot be 0",
            "Month cannot be empty",
            DUPLICATE,
            "event: Ensure this field has no more than 50 characters.",
        ],
        "{body}"
    );
    assert_eq!(
        body["Failed"][1],
        json!({"muid": "nobody", "karma": "5", "hashtag": tag, "month": "May", "week": null, "description": null,
               "event": null, "error": "Invalid muid: nobody"})
    );
    let success = body["Success"].as_array().unwrap();
    assert_eq!(success.len(), 2, "{body}");
    let first = &success[0];
    assert_eq!(
        (
            &first["muid"],
            &first["user"],
            &first["task"],
            &first["karma"],
            &first["month"],
            &first["week"],
            &first["description"],
            &first["event"]
        ),
        (
            &json!(h),
            &json!("Throwaway"),
            &json!(tag),
            &json!(10),
            &json!("May"),
            &json!("W1"),
            &json!("d"),
            &json!("e")
        )
    );
    assert_eq!((&success[1]["muid"], &success[1]["week"], &success[1]["karma"]), (&json!(o), &Value::Null, &json!(13)));

    let issued: Vec<(String, String)> =
        sqlx::query_as("SELECT id, code FROM voucher_log WHERE created_by = ? AND id <> ? ORDER BY code")
            .bind(c.id(ADMIN))
            .bind(held["id"].as_str().unwrap())
            .fetch_all(c.pool())
            .await
            .unwrap();
    assert_eq!(
        issued.iter().map(|(_, code)| code.as_str()).collect::<Vec<_>>(),
        [first["code"].as_str().unwrap(), success[1]["code"].as_str().unwrap()]
    );
    for (id, code) in &issued {
        assert_eq!(c.audit(code).await, [("VOUCHER_IMPORT".to_owned(), c.id(ADMIN).to_owned())]);
        wait_for_worker_job(MAIL, &json!([id, "import"])).await;
    }
    // The same file again: every row fails, nothing is issued.
    let again = upload(&c, ADMIN, "voucher_log", &file(&rows[..1])).await;
    assert_eq!(again.ok()["Failed"][0]["error"], DUPLICATE);
    assert_eq!(again.ok()["Success"], json!([]));
    c.finish().await;
}

#[tokio::test]
async fn an_import_refuses_files_it_cannot_read() {
    let Some(c) = Crew::start().await else { return };
    let good = file(&[vec![json!(c.muid(HOLDER)), json!(1), json!("#x"), json!("May")]]);
    upload(&c, ADMIN, "other", &good).await.assert_bad("File not found.");
    let res = upload(&c, ADMIN, "voucher_log", b"muid,karma\nx,1\n").await;
    res.assert_bad("Invalid file.");
    conforms("POST", &op("import/"), &res);
    upload(&c, ADMIN, "voucher_log", &sheet(vec![])).await.assert_bad("Empty csv file.");
    let no_week: Vec<Value> = HEADERS.iter().filter(|h| **h != "week").map(|h| json!(h)).collect();
    upload(&c, ADMIN, "voucher_log", &sheet(vec![no_week, vec![json!("x")]]))
        .await
        .assert_bad("week does not exist in the file.");
    let many: Vec<Vec<Value>> = (0..1001).map(|i| vec![json!(format!("m{i}")), json!(1)]).collect();
    upload(&c, ADMIN, "voucher_log", &file(&many)).await.assert_bad("File has too many rows (max 1000).");
    let big = vec![b'x'; 5 * 1024 * 1024 + 1];
    upload(&c, ADMIN, "voucher_log", &big).await.assert_bad("A file may hold at most 5 MiB.");
    let none: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voucher_log WHERE created_by = ?")
        .bind(c.id(ADMIN))
        .fetch_one(c.pool())
        .await
        .unwrap();
    assert_eq!(none, 0);
    c.finish().await;
}
