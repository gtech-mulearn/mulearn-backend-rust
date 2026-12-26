//! The integrations crate: KKEM's links and partner reads, QSeverse's
//! credentials, and the retired Wadhwani paths.
//!
//! KKEM's secrets live in the test database's DWMS row, which [`dwms`] sets
//! once per run to known test values (the base URL is the process-wide fake
//! KKEM, [`fake::kkem`]); no test reads the row's earlier values. Every app
//! here names a fake QSeverse or none ([`app`]), so no test reaches a real
//! partner.

mod authorization;
mod fake;
mod login;
mod partner;
mod qseverse;
mod reads;

use std::num::NonZeroU32;

use aws_lc_rs::cipher::{AES_256, PaddedBlockEncryptingKey, UnboundCipherKey};
use base64::Engine as _;
use sqlx::MySqlPool;

use crate::common::{Fixture, Pending, TestApp};

/// The partner key KKEM sends (and μLearn sends to KKEM) in tests.
pub const PARTNER_KEY: &str = "test-kkem-partner-key";
/// The link passphrase in tests.
pub const PASSPHRASE: &str = "test-kkem-link-passphrase";
/// QSeverse's API key in tests.
pub const QS_KEY: &str = "test-qseverse-key";

/// Sets the DWMS row to the test values, once per run: inserted when the
/// database has none, else overwritten (the earlier values are never read).
pub async fn dwms(pool: &MySqlPool) {
    static ONCE: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    ONCE.get_or_init(|| async {
        let url = fake::kkem().url.clone();
        let rows: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM integration WHERE name = 'DWMS'").fetch_one(pool).await.unwrap();
        assert!(rows <= 1, "the test database has {rows} DWMS rows");
        let sql = if rows == 0 {
            "INSERT INTO integration (token, auth_token, base_url, id, name, created_at, updated_at)
             VALUES (?, ?, ?, 'mulearn-rs-test-dwms', 'DWMS', UTC_TIMESTAMP(), UTC_TIMESTAMP())"
        } else {
            "UPDATE integration SET token = ?, auth_token = ?, base_url = ?, updated_at = UTC_TIMESTAMP() WHERE name = 'DWMS'"
        };
        sqlx::query(sql).bind(PARTNER_KEY).bind(PASSPHRASE).bind(&url).execute(pool).await.unwrap();
    })
    .await;
}

/// The DWMS row's id.
pub async fn dwms_id(pool: &MySqlPool) -> String {
    sqlx::query_scalar("SELECT id FROM integration WHERE name = 'DWMS'").fetch_one(pool).await.unwrap()
}

/// A test app with the DWMS row set and QSeverse at `qseverse` (`None`:
/// no QSeverse key, so every QSeverse call fails before leaving).
pub async fn app(qseverse: Option<&str>) -> Option<TestApp> {
    let overrides = match qseverse {
        Some(url) => [("QSEVERSE_BASE_URL", url), ("QSEVERSE_API_KEY", QS_KEY)],
        None => [("QSEVERSE_BASE_URL", "http://127.0.0.1:9"), ("QSEVERSE_API_KEY", "")],
    };
    let t = Pending::new(&overrides).await?.start().await;
    dwms(&t.pool).await;
    Some(t)
}

/// A jsid no other test uses: `prefix` then digits, 18 in all (the fake
/// KKEM answers by prefix).
pub fn jsid(prefix: &str) -> String {
    let n = uuid::Uuid::new_v4().as_u128() % 10u128.pow(17);
    format!("{prefix}{n:017}")[..18].to_owned()
}

/// A KKEM link for the query string `text`, built as KKEM builds one,
/// independently of the crate: PBKDF2 and AES from `aws-lc-rs`.
pub fn seal(text: &str) -> String {
    let salt: [u8; 16] = uuid::Uuid::new_v4().into_bytes();
    let mut key = [0u8; 32];
    let rounds = NonZeroU32::new(10_000).unwrap();
    aws_lc_rs::pbkdf2::derive(aws_lc_rs::pbkdf2::PBKDF2_HMAC_SHA256, rounds, &salt, PASSPHRASE.as_bytes(), &mut key);
    let cipher = PaddedBlockEncryptingKey::ecb_pkcs7(UnboundCipherKey::new(&AES_256, &key).unwrap()).unwrap();
    let mut body = text.as_bytes().to_vec();
    cipher.encrypt(&mut body).unwrap();
    let mut data = salt.to_vec();
    data.extend(body);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

/// A link with these fields (`None` left out).
pub fn link(jsid: &str, dwms_id: Option<&str>, mu_id: Option<&str>) -> String {
    let mut q = form_urlencoded::Serializer::new(String::new());
    q.append_pair("jsid", jsid);
    if let Some(d) = dwms_id {
        q.append_pair("dwms_id", d);
    }
    if let Some(m) = mu_id {
        q.append_pair("mu_id", m);
    }
    seal(&q.finish())
}

/// The account's email.
pub async fn email(pool: &MySqlPool, user: &Fixture) -> String {
    sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(&user.id).fetch_one(pool).await.unwrap()
}

/// The user's DWMS links: `(id, integration_value, verified, additional_field)`.
pub async fn links_of(pool: &MySqlPool, user: &Fixture) -> Vec<(String, String, bool, Option<String>)> {
    sqlx::query_as(
        "SELECT a.id, a.integration_value, a.verified, a.additional_field FROM integration_authorization a
         JOIN integration i ON i.id = a.integration_id WHERE i.name = 'DWMS' AND a.user_id = ? ORDER BY a.id",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap()
}
