//! `GET dashboard/ig/csv/`: every group's card as a CSV download, for
//! Admins.

use std::io::Read as _;

use axum::http::StatusCode;
use serde_json::json;

use super::{IG, LONE, drop_igs, insert_ig, serial};
use crate::common::{TestApp, admin, pick, token};

const MARK: &str = "W4 csv ";

#[tokio::test]
async fn admins_download_every_group_in_id_order() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    drop_igs(pool, MARK).await;
    let boss = admin(pool).await;
    let id = insert_ig(pool, &format!("{MARK}Group, \"quoted\""), "W4CSV", "active", &boss.id, &json!([])).await;
    let path = format!("{IG}/csv/");
    let learner = pick(pool, LONE, 4).await;
    assert_eq!(t.get(&path, Some(&token(&learner))).await.status, StatusCode::FORBIDDEN);
    assert_eq!(t.get(&path, None).await.status, StatusCode::FORBIDDEN);

    let res = t.get(&path, Some(&token(&boss))).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-disposition"], "attachment; filename=\"Interest Group.csv\"");
    assert_eq!(res.headers["content-encoding"], "gzip");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    assert!(text.starts_with(&platform::csv_export::line(&groups::card::FIELDS.map(str::to_owned))));
    let first: String =
        sqlx::query_scalar("SELECT id FROM interest_group ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let second_line = text.split_once("\r\n").unwrap().1;
    assert!(second_line.starts_with(&format!("{first},")), "ordered by id");
    // The new group's row is its card, emails shown.
    let card = t.get(&format!("{IG}/get/{id}/"), Some(&token(&boss))).await;
    let card = card.ok()["interestGroup"].clone();
    let row: Vec<String> = groups::card::FIELDS.iter().map(|f| platform::csv_export::cell(&card[*f])).collect();
    let line = format!("\r\n{}", platform::csv_export::line(&row));
    assert!(text.contains(&line), "{line} in {}", &text[text.len().saturating_sub(400)..]);
    assert!(text.contains("\"W4 csv Group, \"\"quoted\"\"\""));
    assert_eq!(t.json("POST", &path, Some(&token(&boss)), &json!({})).await.status, StatusCode::METHOD_NOT_ALLOWED);
    drop_igs(pool, MARK).await;
}
