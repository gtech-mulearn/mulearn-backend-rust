//! Donation rows: the donor and the donation written in one transaction
//! (W5-DON-6), one donation per Razorpay payment id (W5-DON-1, the unique
//! key `uq_donation_payment_id`).
//!
//! [`record`] reads the payment's donation first and answers it as a
//! [`Recorded::Replay`], writing nothing; a verify racing another for the
//! same payment meets the unique key, rolls back and answers the winner's
//! row the same way. Two first donations of one email can deadlock on the
//! donor index's gap locks; the loser is retried.

use chrono::NaiveDateTime;
use sqlx::{MySqlConnection, MySqlPool};

use crate::donor::{self, Legacy};
use crate::form::Donor;

/// A donation as stored.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Stored {
    /// `id`.
    pub id: String,
    /// The amount in paise.
    pub paise: i64,
    /// `currency`.
    pub currency: String,
    /// `payment_method`.
    pub payment_method: String,
    /// `donation_type`.
    pub donation_type: String,
    /// `created_at`, whole seconds, UTC.
    pub created_at: NaiveDateTime,
}

/// A donation to write.
#[derive(Debug, Clone)]
pub struct New<'a> {
    /// The order or subscription id.
    pub order_id: Option<&'a str>,
    /// The payment id.
    pub payment_id: Option<&'a str>,
    /// `payment_method`.
    pub payment_method: &'a str,
    /// The amount in paise.
    pub paise: i64,
    /// `currency`.
    pub currency: &'a str,
    /// `donation_type`.
    pub donation_type: &'a str,
    /// `donation_name` (W5-DON-7).
    pub donation_name: &'a str,
    /// `is_paid`.
    pub is_paid: bool,
    /// `payment_status` (W5-DON-11).
    pub status: &'a str,
    /// `reference_code`.
    pub reference_code: Option<&'a str>,
    /// `proof_url`.
    pub proof_url: Option<&'a str>,
}

/// What [`record`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recorded {
    /// The donation was written now.
    Fresh(Stored),
    /// The payment's donation was already there; nothing was written.
    Replay(Stored),
}

const SELECT: &str = "SELECT id, CAST(amount * 100 AS SIGNED) AS paise, COALESCE(currency, '') AS currency,
    COALESCE(payment_method, '') AS payment_method, donation_type, CAST(created_at AS DATETIME) AS created_at
    FROM donation";

/// The donation of `payment_id`.
///
/// # Errors
/// The query fails.
pub async fn find(conn: &mut MySqlConnection, payment_id: &str) -> sqlx::Result<Option<Stored>> {
    let sql = format!("{SELECT} WHERE payment_id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(payment_id).fetch_optional(conn).await
}

/// The donation `id`.
async fn by_id(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Stored> {
    let sql = format!("{SELECT} WHERE id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(conn).await
}

/// Inserts `new` for `donor_id` at `now`: its id.
async fn insert(conn: &mut MySqlConnection, donor_id: &str, new: &New<'_>, now: NaiveDateTime) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO donation (id, donor_id, order_id, payment_id, payment_method, amount, currency, donation_type,
         is_paid, created_at, donation_name, payment_status, reference_code, proof_url)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(donor_id)
    .bind(new.order_id)
    .bind(new.payment_id)
    .bind(new.payment_method)
    .bind(crate::amount::decimal_text(new.paise))
    .bind(new.currency)
    .bind(new.donation_type)
    .bind(new.is_paid)
    .bind(now)
    .bind(new.donation_name)
    .bind(new.status)
    .bind(new.reference_code)
    .bind(new.proof_url)
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

/// Whether `e` is MySQL's deadlock (1213), which a retry may pass.
fn deadlock(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|d| d.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>())
        .is_some_and(|d| d.number() == 1213)
}

/// Whether `e` is a duplicate key.
fn duplicate(e: &sqlx::Error) -> bool {
    e.as_database_error().is_some_and(sqlx::error::DatabaseError::is_unique_violation)
}

/// One attempt of [`record`].
async fn attempt(
    pool: &MySqlPool,
    donor: &Donor,
    legacy: Legacy<'_>,
    admin: &str,
    new: &New<'_>,
    now: NaiveDateTime,
) -> sqlx::Result<Recorded> {
    let mut tx = pool.begin().await?;
    if let Some(payment) = new.payment_id
        && let Some(stored) = find(&mut tx, payment).await?
    {
        tx.rollback().await?;
        return Ok(Recorded::Replay(stored));
    }
    let donor_id = donor::upsert(&mut tx, donor, legacy, admin, now).await?;
    let id = insert(&mut tx, &donor_id, new, now).await?;
    let stored = by_id(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(Recorded::Fresh(stored))
}

/// Writes the donor and `new` in one transaction, created by `admin` at
/// `now`, unless the payment already has its donation.
///
/// # Errors
/// A query fails (a deadlock three times running).
pub async fn record(
    pool: &MySqlPool,
    donor: &Donor,
    legacy: Legacy<'_>,
    admin: &str,
    new: &New<'_>,
    now: NaiveDateTime,
) -> sqlx::Result<Recorded> {
    let mut tries = 0;
    loop {
        tries += 1;
        match attempt(pool, donor, legacy, admin, new, now).await {
            Err(e) if duplicate(&e) && new.payment_id.is_some() => {
                let mut conn = pool.acquire().await?;
                let payment = new.payment_id.unwrap_or_default();
                return match find(&mut conn, payment).await? {
                    Some(stored) => Ok(Recorded::Replay(stored)),
                    None => Err(e),
                };
            }
            Err(e) if deadlock(&e) && tries < 3 => {}
            other => return other,
        }
    }
}
