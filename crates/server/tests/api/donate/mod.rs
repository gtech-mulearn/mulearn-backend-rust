//! Wave 5 donations (`crates/donate`).
//!
//! Every test runs its own fake Razorpay ([`fake`]) and its own system
//! admin account (`SYSTEM_ADMIN_ID`, the donors' creator), and gives its
//! donors emails with a fresh mark. [`Desk::finish`] removes the donations,
//! the donors and the account.

mod bank;
mod fake;
mod orders;
mod verify;

use std::fmt::Write as _;

use axum::body::Body;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::MySqlPool;
use tokio::sync::RwLockReadGuard;

use crate::common::{Fixture, Pending, RAZORPAY, Res, TestApp, adding_accounts, drop_account, json_request, throwaway};
use fake::FakeRazorpay;

/// The routes' prefix under `/api/v1/`.
pub const DONATE: &str = "donate";
/// The receipt job.
pub const RECEIPT: &str = donate::mail::TASK;

/// A test's app, fake Razorpay, admin and mark.
pub struct Desk {
    pub t: TestApp,
    pub rz: FakeRazorpay,
    pub admin: Fixture,
    pub mark: String,
    _accounts: RwLockReadGuard<'static, ()>,
}

impl Desk {
    /// The app over a fresh fake Razorpay and admin.
    pub async fn start() -> Option<Self> {
        let accounts = adding_accounts().await;
        let rz = FakeRazorpay::start().await;
        let probe = Pending::new(&[]).await?;
        let admin = throwaway(&probe.pool, "w5d").await;
        drop(probe);
        let p = Pending::new(&[("MULEARN_RS_RAZORPAY_BASE_URL", &rz.url), ("SYSTEM_ADMIN_ID", &admin.id)]).await?;
        let mark = format!("w5d{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        Some(Self { t: p.start().await, rz, admin, mark, _accounts: accounts })
    }

    /// The pool.
    pub fn pool(&self) -> &MySqlPool {
        &self.t.pool
    }

    /// A donor email of this test.
    pub fn email(&self, who: &str) -> String {
        format!("{who}.{}@example.org", self.mark)
    }

    /// A JSON POST to `donate/<path>` from client address `ip`.
    pub async fn post(&self, path: &str, body: &Value, ip: &str) -> Res {
        let mut req = json_request("POST", &format!("{DONATE}/{path}"), None, body);
        req.headers_mut().insert("x-forwarded-for", ip.parse().unwrap());
        self.t.call(req).await
    }

    /// A raw POST (any content type) to `donate/<path>`.
    pub async fn post_raw(&self, path: &str, content_type: &str, body: &'static str) -> Res {
        let req = crate::common::request("POST", &format!("{DONATE}/{path}"), None)
            .header("content-type", content_type)
            .body(Body::from(body))
            .unwrap();
        self.t.call(req).await
    }

    /// The donations of this test's donors: `(payment_id, amount, type, status, is_paid, name)`.
    pub async fn donations(&self) -> Vec<(Option<String>, String, String, String, bool, Option<String>)> {
        sqlx::query_as(
            "SELECT d.payment_id, CAST(d.amount AS CHAR), d.donation_type, d.payment_status, d.is_paid, d.donation_name
             FROM donation d JOIN donor o ON o.id = d.donor_id WHERE o.created_by = ? ORDER BY d.created_at, d.id",
        )
        .bind(&self.admin.id)
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    /// The donors this test made: `(email, name, company, phone, pan, address, is_organisation)`.
    #[allow(clippy::type_complexity)]
    pub async fn donors(
        &self,
    ) -> Vec<(String, String, Option<String>, Option<String>, Option<String>, Option<String>, bool)> {
        sqlx::query_as(
            "SELECT email, name, company, phone_number, pan_number, address, COALESCE(is_organisation, 0) = 1
             FROM donor WHERE created_by = ? ORDER BY created_at, id",
        )
        .bind(&self.admin.id)
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    /// Removes the donations, donors and the admin account.
    pub async fn finish(self) {
        let pool = self.t.pool.clone();
        let sql = "DELETE d FROM donation d JOIN donor o ON o.id = d.donor_id WHERE o.created_by = ?";
        sqlx::query(sql).bind(&self.admin.id).execute(&pool).await.unwrap();
        sqlx::query("DELETE FROM donor WHERE created_by = ?").bind(&self.admin.id).execute(&pool).await.unwrap();
        drop_account(&pool, &self.admin).await;
    }
}

/// Checkout's signature of `message` under the test secret.
pub fn sign(message: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(RAZORPAY.1.as_bytes()).unwrap();
    mac.update(message.as_bytes());
    mac.finalize().into_bytes().iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

/// A donor's form.
pub fn donor_form(email: &str, amount: &Value) -> Value {
    json!({"amount": amount, "name": "Asha Nair", "email": email, "phone_number": "9876543210", "pan_number": "ABCDE1234F",
           "address": "12 MG Road, Kochi", "donation_name": "In memory"})
}
