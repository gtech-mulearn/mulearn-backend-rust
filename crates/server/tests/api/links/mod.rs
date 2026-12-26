//! The `links` crate's routes: short links created, edited and deleted with
//! audit rows, the list, the click analytics and who may use them.
//!
//! Each test acts as a fresh Admin ([`Staff`]); the links it makes name
//! that account or accounts it adds, so dropping them takes the links and
//! their clicks away (the foreign keys cascade). Only these tests write
//! `url_shortener`, and the list answers differently for an empty table,
//! so they take turns ([`start`]).

mod reads;
mod writes;

use serde_json::{Value, json};
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard};

use crate::admin::{Staff, assert_message};
use crate::common::Res;

/// The routes' prefix.
pub const BASE: &str = "/api/v1/url-shortener";

/// Held by a test for its whole run: the link tests take turns.
static LINKS: Mutex<()> = Mutex::const_new(());

/// A test's turn and its fresh Admin, or `None` when DB tests are off.
pub async fn start() -> Option<(MutexGuard<'static, ()>, Staff)> {
    let turn = LINKS.lock().await;
    let s = Staff::start().await?;
    Some((turn, s))
}

/// Posts a create.
pub async fn create(s: &Staff, body: &Value) -> Res {
    s.send("POST", &format!("{BASE}/create/"), body).await
}

/// The id of the link holding `short`, if any.
pub async fn link_id(pool: &MySqlPool, short: &str) -> Option<String> {
    sqlx::query_scalar("SELECT id FROM url_shortener WHERE short_url = ?")
        .bind(short)
        .fetch_optional(pool)
        .await
        .unwrap()
}

/// A link stored directly (bypassing the checks), made and last edited by
/// `by` at the given times: its id.
pub async fn stored(
    pool: &MySqlPool,
    by: &str,
    (title, short, long): (&str, &str, &str),
    times: (&str, &str),
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO url_shortener (id, title, short_url, long_url, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(title)
    .bind(short)
    .bind(long)
    .bind(by)
    .bind(times.1)
    .bind(by)
    .bind(times.0)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// One click on link `link`: browser, platform, device, source, IP, city,
/// region and country, at `at`.
pub async fn click(pool: &MySqlPool, link: &str, values: [Option<&str>; 8], at: &str) {
    let [browser, os, device, referrer, ip, city, region, country] = values;
    sqlx::query(
        "INSERT INTO url_shortener_tracker (id, url_shortener_id, ip_address, browser, operating_system, version,
                                            device_type, city, region, country, location, referrer, created_at)
         VALUES (UUID(), ?, ?, ?, ?, NULL, ?, ?, ?, ?, NULL, ?, ?)",
    )
    .bind(link)
    .bind(ip)
    .bind(browser)
    .bind(os)
    .bind(device)
    .bind(city)
    .bind(region)
    .bind(country)
    .bind(referrer)
    .bind(at)
    .execute(pool)
    .await
    .unwrap();
}

/// Asserts a 400 whose message holds these field errors after Django's
/// empty `general` list.
pub fn assert_fields(res: &Res, fields: &Value) {
    let mut message = json!({"general": []});
    message.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    assert_message(res, &message);
}
