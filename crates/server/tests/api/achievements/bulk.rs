//! `bulk-issue/` and its template.

use std::fmt::Write as _;
use std::io::Write;

use axum::body::Body;
use axum::http::{StatusCode, header};
use serde_json::json;

use super::{ACH, Ach};
use crate::common::{Res, multipart, request};

const TEMPLATE: &[u8] = include_bytes!("../../../../achievements/assets/achievement_bulk_import_template.xlsx");
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// A one-sheet workbook of text cells (inline strings).
fn workbook(rows: &[&[&str]]) -> Vec<u8> {
    let cells = |r: usize, row: &[&str]| {
        row.iter().enumerate().filter(|(_, v)| !v.is_empty()).fold(String::new(), |mut out, (c, v)| {
            let col = char::from(b'A' + u8::try_from(c).unwrap());
            write!(out, r#"<c r="{col}{r}" t="inlineStr"><is><t>{v}</t></is></c>"#).unwrap();
            out
        })
    };
    let data = rows.iter().enumerate().fold(String::new(), |mut out, (i, row)| {
        write!(out, r#"<row r="{}">{}</row>"#, i + 1, cells(i + 1, row)).unwrap();
        out
    });
    let ns = "http://schemas.openxmlformats.org";
    let parts = [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="{ns}/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#
            ),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{ns}/package/2006/relationships"><Relationship Id="rId1" Type="{ns}/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{ns}/spreadsheetml/2006/main" xmlns:r="{ns}/officeDocument/2006/relationships"><sheets><sheet name="Sheet" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="{ns}/package/2006/relationships"><Relationship Id="rId1" Type="{ns}/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet xmlns="{ns}/spreadsheetml/2006/main"><sheetData>{data}</sheetData></worksheet>"#),
        ),
    ];
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in parts {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

async fn upload(t: &Ach, token: &str, field: &str, bytes: &[u8]) -> Res {
    let (content_type, body) = multipart(field, Some("issue.xlsx"), XLSX, bytes);
    let req = request("POST", &format!("{ACH}/bulk-issue/"), Some(token))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    t.t.call(req).await
}

#[tokio::test]
async fn the_template_is_openpyxls_two_headers() {
    let Some(t) = Ach::start().await else { return };
    let res = t.get(&t.holder_token, "bulk-issue/template/").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_TYPE], XLSX);
    assert_eq!(res.headers[header::CONTENT_DISPOSITION], "attachment; filename=achievement_bulk_import_template.xlsx");
    assert_eq!(&res.bytes[..], TEMPLATE);
    assert_eq!(t.get(&t.plain_token, "bulk-issue/template/").await.status, StatusCode::FORBIDDEN);
    t.done().await;
}

#[tokio::test]
async fn each_row_is_issued_granted_or_reported() {
    let Some(t) = Ach::start().await else { return };
    let plain = t.achievement("bulk", false).await;
    let vc = t.achievement("bulk vc", true).await;
    let (m, h) = (t.plain.muid.as_str(), t.holder.muid.as_str());
    let file = workbook(&[
        &["note", "muid", "achievement_id"],
        &["issued", m, &plain],
        &["granted", m, &vc],
        &["blank", "", &plain],
        &["again", m, &plain],
        &["nobody", "no-such-muid", &plain],
        &["nothing", m, "no-such-achievement"],
        &["self", h, &plain],
    ]);
    assert_eq!(upload(&t, &t.plain_token, "excel_file", &file).await.status, StatusCode::FORBIDDEN);
    upload(&t, &t.holder_token, "other", &file).await.assert_bad("No file uploaded");
    upload(&t, &t.holder_token, "excel_file", b"muid,achievement_id")
        .await
        .assert_bad("Error processing file. Check that it is a valid file and try again.");
    upload(&t, &t.holder_token, "excel_file", &workbook(&[&["muid", "achievement"]]))
        .await
        .assert_bad("Missing required headers. Required: ['muid', 'achievement_id']");
    upload(&t, &t.holder_token, "excel_file", include_bytes!("../../../../achievements/fixtures/too_big.xlsx"))
        .await
        .assert_bad("A file may hold at most 200000 cells");
    let res = upload(&t, &t.holder_token, "excel_file", &file).await;
    assert_eq!(res.general(), Some("Bulk issue processing completed"), "{}", res.json);
    assert_eq!(
        res.response(),
        &json!({
            "success_count": 1,
            "eligibility_granted_count": 1,
            "failed_count": 4,
            "failed_rows": [
                {"row": 5, "muid": m, "reason": "Achievement already issued or failed"},
                {"row": 6, "muid": "no-such-muid", "reason": "User not found"},
                {"row": 7, "muid": m, "reason": "Achievement not found"},
                {"row": 8, "muid": h, "reason": "You cannot issue or revoke your own achievements"},
            ],
        })
    );
    assert_eq!((t.holdings(&t.plain, &plain).await, t.holdings(&t.plain, &vc).await), (1, 0));
    assert_eq!(t.grant_status(&t.plain, &vc).await.as_deref(), Some("pending"));
    let again = upload(&t, &t.holder_token, "excel_file", &workbook(&[&["muid", "achievement_id"], &[m, &vc]])).await;
    assert_eq!(again.response()["failed_rows"][0]["reason"], "Already eligible");
    t.done().await;
}

/// The grant row of `user` for `achievement`: (status, source, granted_by).
async fn grant_row(t: &Ach, user: &str, achievement: &str) -> (String, String, String) {
    sqlx::query_as(
        "SELECT status, source, granted_by FROM achievement_eligibility_grant WHERE user_id = ? AND achievement_id = ?",
    )
    .bind(user)
    .bind(achievement)
    .fetch_one(&t.t.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn many_rows_are_written_together_in_file_order() {
    let Some(t) = Ach::start().await else { return };
    let (a1, a2, a3) = (
        t.achievement("bulk 1", false).await,
        t.achievement("bulk 2", false).await,
        t.achievement("bulk 3", false).await,
    );
    let vc = t.achievement("bulk vc", true).await;
    sqlx::query(
        "INSERT INTO achievement_eligibility_grant (id, user_id, achievement_id, status, granted_by, source,
                                                   created_at, updated_at)
         VALUES (UUID(), ?, ?, 'revoked', ?, 'admin_manual', UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&t.admin.id)
    .bind(&vc)
    .bind(&t.admin.id)
    .execute(&t.t.pool)
    .await
    .unwrap();
    let (m, a) = (t.plain.muid.as_str(), t.admin.muid.as_str());
    let file =
        workbook(&[&["muid", "achievement_id"], &[m, &a3], &[a, &a1], &[m, &a1], &[m, &a2], &[m, &vc], &[a, &vc]]);
    let res = upload(&t, &t.holder_token, "excel_file", &file).await;
    assert_eq!(
        res.response(),
        &json!({"success_count": 4, "eligibility_granted_count": 2, "failed_count": 0, "failed_rows": []}),
        "{}",
        res.json
    );
    let issued = vec![("issued".to_owned(), Some(0), json!({"source": "admin_manual"}))];
    for (who, ach) in [(&t.plain, &a3), (&t.admin, &a1), (&t.plain, &a1), (&t.plain, &a2)] {
        assert_eq!((t.holdings(who, ach).await, t.audits(who, ach).await), (1, issued.clone()));
    }
    assert_eq!(t.holdings(&t.admin, &a2).await, 0);
    let pending = ("pending".to_owned(), "bulk_issue".to_owned(), t.holder.id.clone());
    assert_eq!(grant_row(&t, &t.plain.id, &vc).await, pending, "a new grant");
    assert_eq!(grant_row(&t, &t.admin.id, &vc).await, pending, "a revoked grant is renewed");
    t.done().await;
}

#[tokio::test]
async fn a_file_waits_for_the_users_it_names() {
    // It suspends a seeded account: counts of every account wait for it.
    let _accounts = crate::common::adding_accounts().await;
    let Some(t) = Ach::start().await else { return };
    let plain = t.achievement("bulk locked", false).await;
    let file = workbook(&[&["muid", "achievement_id"], &[&t.plain.muid, &plain], &[&t.admin.muid, &plain]]);
    let (content_type, body) = multipart("excel_file", Some("issue.xlsx"), XLSX, &file);
    let req = request("POST", &format!("{ACH}/bulk-issue/"), Some(&t.holder_token))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    let res = t.t.behind_user_lock(&t.plain.id, true, req).await;
    assert_eq!(
        res.response()["failed_rows"],
        json!([{"row": 2, "muid": t.plain.muid, "reason": "User not found"}]),
        "suspended while the file waited: {}",
        res.json
    );
    assert_eq!((t.holdings(&t.plain, &plain).await, t.holdings(&t.admin, &plain).await), (0, 1));
    t.done().await;
}
