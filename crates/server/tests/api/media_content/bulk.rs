//! The CSV import and the export.

use std::io::Read as _;

use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::{Value, json};

use super::{Crew, MC, POSTER_TASK, Part, audits, broadcasts, mark, notified, send_parts};
use crate::common::{Res, wait_for_task};
use crate::notify_feed::GLOBAL;

/// The note of an import with unannounced records.
const NOTE: &str = " It was not announced to all users: that needs the Push Notifications permission.";

/// The import's header.
const HEADER: &str = "content_type,title,topic,date,time,campus,zone,performer,interest_groups,poster_thumbnail";

/// Imports `csv` as the `i`-th account, sent with this content type.
async fn import(c: &Crew, i: usize, csv: &str, content_type: &str) -> Res {
    let parts = [("file", Some(("media.csv", content_type)), csv.as_bytes())];
    send_parts(&c.t, "POST", "bulk/import/", c.tok(i), &parts).await
}

/// The live record titled `title`: its id and content type.
async fn record(c: &Crew, title: &str) -> (String, String) {
    sqlx::query_as("SELECT id, content_type FROM media_content WHERE title = ? AND deleted_at IS NULL")
        .bind(title)
        .fetch_one(c.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn an_import_writes_the_good_rows_and_reports_the_others() {
    let Some(c) = Crew::start(&[], &[&["Associate"]]).await else { return };
    let m = mark();
    let (alpha, _) = c.ig(0, &format!("{m} Alpha")).await;
    let foreign = format!("media_content/posters/{}.png", uuid::Uuid::new_v4());
    let csv = [
        HEADER.to_owned(),
        format!("office_hours,{m} oh,,27/06/2031,10:00,,,Ann,\"{} ALPHA, {m} alpha\",", m.to_uppercase()),
        format!("salt_mango_tree,{m} smt,,2031-06-27,10:00,CET,SOUTH,,,"),
        format!("grab_your_superpowers,{m} gys,,2031-06-27,10:00,,,,,"),
        format!("office_hours,{m} unknown,,27/06/2031,10:00,,,,\"{m} alpha, {m} nope\","),
        format!("bogus,{m} x,,2031-06-27,10:00,,,,,"),
        format!("office_hours,,{m} url,27/06/2031,10:00,,,,,https://cdn.example/p.png"),
        format!("office_hours,{m} key,,27/06/2031,10:00,,,,,{foreign}"),
        "office_hours,short".to_owned(),
    ]
    .join("\r\n");
    let res = import(&c, 0, &csv, "text/csv").await;
    assert_eq!(res.general(), Some(format!("Bulk import completed.{NOTE}").as_str()));
    let out = res.ok();
    assert_eq!((out["success_count"].as_u64(), out["failed_count"].as_u64()), (Some(3), Some(5)), "{out}");
    assert_eq!(out["announcements_skipped"], 2, "the tagged Office Hours and the episode (W4-MED-2)");
    let failed: Vec<(u64, &str)> = out["failed_rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["row"].as_u64().unwrap(), r["title"].as_str().unwrap()))
        .collect();
    let titles = [format!("{m} gys"), format!("{m} unknown"), format!("{m} x"), format!("{m} key"), "short".to_owned()];
    assert_eq!(failed, [(4, titles[0].as_str()), (5, &titles[1]), (6, &titles[2]), (8, &titles[3]), (9, &titles[4])]);
    let reasons: Vec<&Value> = out["failed_rows"].as_array().unwrap().iter().map(|r| &r["reason"]).collect();
    assert_eq!(reasons[0], &json!({"campus": ["This field is required."]}));
    assert_eq!(reasons[1], &json!(format!("Unknown interest group name(s): {m} nope.")));
    assert!(reasons[2].as_str().unwrap().starts_with("Invalid or missing content_type: 'bogus'."));
    assert_eq!(reasons[3], &json!({"poster_thumbnail": ["File key must be an uploaded file."]}));
    // A short row reads its missing cells as empty (W4-MED-7).
    assert_eq!(reasons[4], &json!({"date": ["This field is required."], "time": ["This field is required."]}));

    let (oh, _) = record(&c, &format!("{m} oh")).await;
    let igs: Vec<String> = sqlx::query_scalar("SELECT ig_id FROM ig_media_content_link WHERE media_content_id = ?")
        .bind(&oh)
        .fetch_all(c.pool())
        .await
        .unwrap();
    assert_eq!(igs, [alpha], "names match case-insensitively, each group once (W4-MED-8, W4-MED-4)");
    assert_eq!(record(&c, &format!("{m} smt")).await.1, "salt_mango_tree");
    let (url, _) = record(&c, &format!("{m} url")).await;
    wait_for_task(POSTER_TASK, &json!([url, "https://cdn.example/p.png", "posters", "poster_thumbnail"])).await;
    let actions: Vec<String> = audits(c.pool(), &oh).await.into_iter().map(|(a, _)| a).collect();
    assert_eq!(actions, ["MEDIA_CONTENT_IMPORT"]);
    c.finish().await;
}

#[tokio::test]
async fn an_import_refuses_files_it_cannot_read() {
    let Some(c) = Crew::start(&[], &[&["Admins"]]).await else { return };
    let none: [Part<'_>; 1] = [("other", Some(("a.csv", "text/csv")), b"x")];
    send_parts(&c.t, "POST", "bulk/import/", c.tok(0), &none).await.assert_bad("File is required.");
    let text: [Part<'_>; 1] = [("file", None, b"content_type\n")];
    send_parts(&c.t, "POST", "bulk/import/", c.tok(0), &text).await.assert_bad("File is required.");
    let row = "bogus,x,,2031-06-27,10:00,,,,,";
    import(&c, 0, &format!("{HEADER}\n{row}"), "application/json")
        .await
        .assert_bad("Invalid file type. Please upload a CSV file.");
    import(&c, 0, &format!("{HEADER}\n\n"), "text/csv").await.assert_bad("CSV file is empty. No records to import.");
    let parts = [("file", Some(("a.csv", "text/csv")), &b"content_type\n\xff\xfe\n"[..])];
    let res = send_parts(&c.t, "POST", "bulk/import/", c.tok(0), &parts).await;
    res.assert_bad("Error reading CSV file. Ensure it is UTF-8 encoded.");

    let rows = |n: usize| std::iter::once(HEADER).chain(std::iter::repeat_n(row, n)).collect::<Vec<_>>().join("\n");
    let res = import(&c, 0, &rows(200), "application/vnd.ms-excel").await;
    assert_eq!(res.ok()["failed_count"], 200, "200 rows are read");
    import(&c, 0, &rows(201), "text/csv")
        .await
        .assert_bad("CSV file has more than 200 rows. Split it into smaller files.");
    c.finish().await;
}

#[tokio::test]
async fn an_admin_import_announces_every_record() {
    let _all = GLOBAL.write().await;
    let Some(c) = Crew::start(&[], &[&["Admins"], &[]]).await else { return };
    let m = mark();
    let (a, _) = c.ig(0, &format!("{m} A")).await;
    c.learner(1, &a).await;
    let csv = [
        HEADER.to_owned(),
        format!("inspiration_station,,{m} is,2031-06-27,10:00,CET,,,,"),
        format!("office_hours,{m} oh,,27/06/2031,10:00,,,,{m} a,"),
    ]
    .join("\n");
    let res = import(&c, 0, &csv, "text/csv").await;
    assert_eq!(res.general(), Some("Bulk import completed."));
    assert_eq!(res.ok()["announcements_skipped"], 0);
    let (is, _) = record(&c, &format!("{m} is")).await;
    assert_eq!(broadcasts(c.pool(), &is).await, [format!("INSPIRATION_STATION_ANNOUNCED:{is}:1")]);
    let (oh, _) = record(&c, &format!("{m} oh")).await;
    assert_eq!(notified(c.pool(), &oh).await, [c.id(1)]);
    c.finish().await;
}

#[tokio::test]
async fn an_export_lists_a_shows_live_records_newest_first() {
    let Some(c) = Crew::start(&[], &[&["Associate"]]).await else { return };
    let m = mark();
    let (a, _) = c.ig(0, &format!("{m} A")).await;
    let (b, _) = c.ig(0, &format!("{m} B")).await;
    let day = Utc::now().date_naive() + Duration::days(40);
    let late = c.record(0, "office_hours", &format!("{m} late"), day + Duration::days(1)).await;
    let mut tied = Vec::new();
    for n in 0..2 {
        let id = c.record(0, "office_hours", &format!("{m} tie {n}"), day).await;
        sqlx::query("UPDATE media_content SET created_at = '2025-01-01 00:00:00' WHERE id = ?")
            .bind(&id)
            .execute(c.pool())
            .await
            .unwrap();
        tied.push(id);
    }
    tied.sort();
    let gone = c.record(0, "office_hours", &format!("{m} gone"), day).await;
    sqlx::query("UPDATE media_content SET deleted_at = UTC_TIMESTAMP(6) WHERE id = ?")
        .bind(&gone)
        .execute(c.pool())
        .await
        .unwrap();
    let body =
        json!({"title": format!("{m}, tagged"), "date": "01/01/2020", "time": "10:00", "interest_groups": [a, b]});
    let tagged = c.json("POST", "office-hours/", Some(0), &body).await.ok()["id"].as_str().unwrap().to_owned();

    let res = c.t.get(&format!("{MC}/bulk/export/office_hours/"), c.tok(0)).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-disposition"], "attachment; filename=\"office_hours_export.csv\"");
    assert_eq!(res.headers["content-encoding"], "gzip");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    let lines: Vec<&str> = text.split("\r\n").collect();
    let header = "id,title,performer,designation,description,date,time,link,interest_groups,poster_thumbnail,status,created_at,updated_at";
    assert_eq!(lines[0], header);
    let at = |id: &str| lines.iter().position(|l| l.starts_with(id));
    assert_eq!(at(&gone), None, "a deleted record is not exported");
    let order: Vec<usize> = [&late, &tied[0], &tied[1], &tagged].iter().map(|id| at(id).unwrap()).collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "date, then made, then id (W4-MED-9): {order:?}");
    let row = lines[at(&tagged).unwrap()];
    let groups = format!("\"['{m} A', '{m} B']\"");
    assert!(
        row.starts_with(&format!("{tagged},\"{m}, tagged\",,,,2020-01-01,10:00:00,,{groups},,completed,")),
        "{row}"
    );
    let res = c.t.get(&format!("{MC}/bulk/export/comics/"), c.tok(0)).await;
    res.assert_bad(
        "Invalid content type. Must be office_hours, salt_mango_tree, inspiration_station, or grab_your_superpowers.",
    );
    let episodes = c.t.get(&format!("{MC}/bulk/export/salt_mango_tree/"), c.tok(0)).await;
    let mut text = String::new();
    flate2::read::GzDecoder::new(&episodes.bytes[..]).read_to_string(&mut text).unwrap();
    assert!(text.starts_with("id,topic,campus,zone,date,time,description,link,status,created_at,updated_at\r\n"));
    c.finish().await;
}
