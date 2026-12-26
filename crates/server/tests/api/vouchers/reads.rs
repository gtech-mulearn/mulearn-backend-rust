//! The list, the CSV export and the import template.

use std::io::{Cursor, Read as _};

use axum::http::{StatusCode, header};
use calamine::{Data, Reader, Xlsx};
use serde_json::json;

use super::{ADMIN, Crew, HOLDER, OTHER, op};
use crate::openapi::conforms;

/// The cells of sheet `name`, as text (empty for anything else).
fn cells(book: &mut Xlsx<Cursor<Vec<u8>>>, name: &str) -> Vec<Vec<String>> {
    let range = book.worksheet_range(name).unwrap();
    range
        .rows()
        .map(|r| r.iter().map(|c| if let Data::String(s) = c { s.clone() } else { String::new() }).collect())
        .collect()
}

#[tokio::test]
async fn the_list_searches_sorts_and_pages() {
    let Some(c) = Crew::start().await else { return };
    let (_, tag) = c.task("r", false).await;
    for (holder, karma, week) in [(HOLDER, 7, "W1"), (OTHER, 70, "W2"), (HOLDER, 40, "W3")] {
        let body = json!({"user": c.muid(holder), "task": tag, "karma": karma, "month": "May", "week": week});
        c.json("POST", "create/", ADMIN, &body).await.ok();
    }
    let path = format!("?search={}&sortBy=-karma&perPage=2", c.mark);
    let page = c.get(&path, ADMIN).await;
    conforms("GET", &op(""), &page);
    let body = page.ok();
    assert_eq!(body["pagination"]["count"], 3, "{body}");
    assert_eq!(body["pagination"]["isNext"], true);
    let karmas: Vec<&serde_json::Value> = body["data"].as_array().unwrap().iter().map(|v| &v["karma"]).collect();
    assert_eq!(karmas, [&json!(70), &json!(40)]);
    let row = &body["data"][0];
    let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, vouchers::rows::COLUMNS);
    assert_eq!(
        (&row["muid"], &row["task"], &row["updated_by"]),
        (&json!(c.muid(OTHER)), &json!(format!("{} task r", c.mark)), &json!("Throwaway"))
    );
    // The alias route lists too; without a sort the order is the id's.
    let all = c.get(&format!("create/?search={}", c.mark), ADMIN).await;
    let ids: Vec<&str> = all.ok()["data"].as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted);
    let none = c.get(&format!("?search={}-none", c.mark), ADMIN).await;
    assert_eq!(none.ok()["pagination"]["count"], 0);
    c.finish().await;
}

#[tokio::test]
async fn the_export_streams_every_voucher_as_gzip_csv() {
    let Some(c) = Crew::start().await else { return };
    let (_, tag) = c.task("x", false).await;
    let first = c.create(HOLDER, &tag, "May", "W1").await;
    let second = c.create(OTHER, &tag, "May", "W2").await;
    c.claim(second["id"].as_str().unwrap()).await;
    // Made in the same second the two would fall back to id order: date the first later.
    sqlx::query("UPDATE voucher_log SET created_at = created_at + INTERVAL 1 HOUR WHERE id = ?")
        .bind(first["id"].as_str().unwrap())
        .execute(c.pool())
        .await
        .unwrap();
    let res = c.get("export/", ADMIN).await;
    assert_eq!(res.status, StatusCode::OK);
    conforms("GET", &op("export/"), &res);
    assert_eq!(res.headers[header::CONTENT_DISPOSITION], "attachment; filename=\"Voucher Log.csv\"");
    assert_eq!(res.headers[header::CONTENT_ENCODING], "gzip");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!(lines[0], vouchers::rows::COLUMNS.join(","));
    let line = |id: &str| lines.iter().position(|l| l.starts_with(id)).unwrap_or_else(|| panic!("{id} missing"));
    let (a, b) = (line(first["id"].as_str().unwrap()), line(second["id"].as_str().unwrap()));
    assert!(b < a, "created_at order");
    let task = format!("{} task x", c.mark);
    let code = first["code"].as_str().unwrap();
    let start = format!(
        "{},{code},Throwaway,{task},{tag},25,May,W1,False,,,Throwaway,Throwaway,",
        first["id"].as_str().unwrap()
    );
    assert!(lines[a].starts_with(&start), "{}", lines[a]);
    assert!(lines[a].ends_with(&format!(",{}", c.muid(HOLDER))), "{}", lines[a]);
    assert!(lines[b].contains(",True,"), "{}", lines[b]);
    c.finish().await;
}

#[tokio::test]
async fn the_template_lists_live_hashtags_months_and_weeks() {
    let Some(c) = Crew::start().await else { return };
    let (_, live_b) = c.task("b", false).await;
    let (_, live_a) = c.task("a", false).await;
    let (_, gone) = c.task("c", true).await;
    let res = c.get("base-template/", ADMIN).await;
    assert_eq!(res.status, StatusCode::OK);
    conforms("GET", &op("base-template/"), &res);
    assert_eq!(res.headers[header::CONTENT_TYPE], platform::sheet::XLSX);
    assert_eq!(res.headers[header::CONTENT_DISPOSITION], "attachment; filename=\"voucher_base_template.xlsx\"");
    let mut book = Xlsx::new(Cursor::new(res.bytes.to_vec())).unwrap();
    assert_eq!(book.sheet_names()[0], "Sheet1", "the import reads the first sheet");
    let header: Vec<String> = vouchers::import::HEADERS.iter().map(|h| (*h).to_owned()).collect();
    assert_eq!(cells(&mut book, "Sheet1"), [header]);
    let defs = cells(&mut book, "Data Definitions");
    assert_eq!(defs[0], ["hashtag", "month", "week"]);
    assert_eq!((defs[1][1].as_str(), defs[12][1].as_str(), defs[5][2].as_str()), ("January", "December", "W5"));
    let tags: Vec<&str> = defs[1..].iter().map(|r| r[0].as_str()).filter(|t| !t.is_empty()).collect();
    let at = |t: &str| tags.iter().position(|x| *x == t);
    assert!(at(&live_a).unwrap() < at(&live_b).unwrap(), "sorted by hashtag");
    assert_eq!(at(&gone), None, "a deleted task is not offered");
    c.finish().await;
}
