//! Donor rows (`get_or_create_donor`): the donor with the email, its empty
//! fields filled, or a new donor.
//!
//! W5-DON-2: a field of an existing donor is written only while it is
//! empty. The donor is the oldest
//! whose email equals the given one, case aside (never an accent-folded
//! match of the column's collation), read `FOR UPDATE` on the email index.
//!
//! The table still has four `NOT NULL` columns from its first version
//! (`payment_id`, `payment_method`, `amount`, `currency`) that Django's
//! model no longer names, so its inserts failed on a strict server: a new
//! donor gets them from its first payment ([`Legacy`]).

use chrono::NaiveDateTime;
use sqlx::MySqlConnection;

use crate::form::Donor;

/// The legacy columns of a new donor.
#[derive(Debug, Clone, Copy)]
pub struct Legacy<'a> {
    /// The first payment's id (empty for a bank transfer).
    pub payment_id: &'a str,
    /// Its method.
    pub payment_method: &'a str,
    /// Its amount in paise.
    pub paise: i64,
    /// Its currency.
    pub currency: &'a str,
}

/// A donor row as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct Stored {
    /// `id`.
    pub id: String,
    /// `email`.
    pub email: String,
    /// `name`.
    pub name: String,
    /// `company`.
    pub company: Option<String>,
    /// `phone_number`.
    pub phone_number: Option<String>,
    /// `pan_number`.
    pub pan_number: Option<String>,
    /// `address`.
    pub address: Option<String>,
    /// `is_organisation`.
    pub is_organisation: Option<bool>,
}

/// `old`, or `new` when `old` is empty.
fn fill(old: Option<&str>, new: &str) -> String {
    match old {
        Some(o) if !o.is_empty() => o.to_owned(),
        _ => new.to_owned(),
    }
}

/// The donor's fields after `new` fills the empty ones of `old`.
///
/// ```
/// use donate::donor::{Stored, filled};
/// use donate::form::Donor;
/// let old = Stored { name: "Asha".into(), phone_number: Some(String::new()), ..Stored::default() };
/// let new = Donor { name: "Mallory".into(), phone_number: "999".into(), is_organisation: true, ..Donor::default() };
/// let d = filled(&old, &new);
/// assert_eq!((d.name.as_str(), d.phone_number.as_str(), d.is_organisation), ("Asha", "999", true));
/// ```
#[must_use]
pub fn filled(old: &Stored, new: &Donor) -> Donor {
    Donor {
        name: fill(Some(&old.name), &new.name),
        email: old.email.clone(),
        phone_number: fill(old.phone_number.as_deref(), &new.phone_number),
        pan_number: fill(old.pan_number.as_deref(), &new.pan_number),
        address: fill(old.address.as_deref(), &new.address),
        company: fill(old.company.as_deref(), &new.company),
        is_organisation: old.is_organisation.unwrap_or(false) || new.is_organisation,
    }
}

/// Whether `stored` already holds `donor`'s fields.
fn same(stored: &Stored, donor: &Donor) -> bool {
    let text = |v: &Option<String>| v.clone().unwrap_or_default();
    stored.name == donor.name
        && text(&stored.phone_number) == donor.phone_number
        && text(&stored.pan_number) == donor.pan_number
        && text(&stored.address) == donor.address
        && text(&stored.company) == donor.company
        && stored.is_organisation.unwrap_or(false) == donor.is_organisation
}

/// The donor of `email` among `rows` (oldest first): the first whose email
/// equals it, case aside.
///
/// ```
/// use donate::donor::{Stored, pick};
/// let rows = [Stored { id: "1".into(), email: "Jöhn@x.org".into(), ..Stored::default() },
///             Stored { id: "2".into(), email: "JOHN@x.org".into(), ..Stored::default() }];
/// assert_eq!(pick(&rows, "john@X.org").map(|r| r.id.as_str()), Some("2"));
/// assert_eq!(pick(&rows, "jon@x.org"), None);
/// ```
#[must_use]
pub fn pick<'r>(rows: &'r [Stored], email: &str) -> Option<&'r Stored> {
    let email = email.to_lowercase();
    rows.iter().find(|r| r.email.to_lowercase() == email)
}

/// The donor of `donor.email`, filled, or a new one: its id.
///
/// # Errors
/// A query fails.
pub async fn upsert(
    conn: &mut MySqlConnection,
    donor: &Donor,
    legacy: Legacy<'_>,
    created_by: &str,
    now: NaiveDateTime,
) -> sqlx::Result<String> {
    let rows: Vec<Stored> = sqlx::query_as(
        "SELECT id, email, name, company, phone_number, pan_number, address, is_organisation FROM donor
         WHERE email = ? ORDER BY created_at, id LIMIT 20 FOR UPDATE",
    )
    .bind(&donor.email)
    .fetch_all(&mut *conn)
    .await?;
    if let Some(old) = pick(&rows, &donor.email) {
        let d = filled(old, donor);
        if !same(old, &d) {
            sqlx::query(
                "UPDATE donor SET name = ?, company = ?, phone_number = ?, pan_number = ?, address = ?,
                 is_organisation = ? WHERE id = ?",
            )
            .bind(&d.name)
            .bind(&d.company)
            .bind(&d.phone_number)
            .bind(&d.pan_number)
            .bind(&d.address)
            .bind(d.is_organisation)
            .bind(&old.id)
            .execute(&mut *conn)
            .await?;
        }
        return Ok(old.id.clone());
    }
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO donor (id, payment_id, payment_method, amount, currency, name, email, company, phone_number,
         pan_number, created_by, created_at, address, is_organisation) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(legacy.payment_id)
    .bind(legacy.payment_method)
    .bind(crate::amount::float(legacy.paise))
    .bind(legacy.currency)
    .bind(&donor.name)
    .bind(&donor.email)
    .bind(&donor.company)
    .bind(&donor.phone_number)
    .bind(&donor.pan_number)
    .bind(created_by)
    .bind(now)
    .bind(&donor.address)
    .bind(donor.is_organisation)
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_non_empty_is_overwritten() {
        let old = Stored {
            name: "A".into(),
            company: Some("Co".into()),
            phone_number: None,
            pan_number: Some("P".into()),
            address: Some(String::new()),
            is_organisation: Some(true),
            ..Stored::default()
        };
        let new = Donor {
            name: "B".into(),
            company: "Other".into(),
            phone_number: "1".into(),
            pan_number: "Q".into(),
            address: "Addr".into(),
            is_organisation: false,
            ..Donor::default()
        };
        let d = filled(&old, &new);
        assert_eq!(
            (d.name.as_str(), d.company.as_str(), d.phone_number.as_str(), d.pan_number.as_str(), d.address.as_str()),
            ("A", "Co", "1", "P", "Addr")
        );
        assert!(d.is_organisation, "true stays true");
        assert!(!same(&old, &d));
        let unchanged = Stored { phone_number: Some("1".into()), address: Some("Addr".into()), ..old.clone() };
        assert!(same(&unchanged, &filled(&unchanged, &new)));
    }

    #[test]
    fn an_empty_new_value_leaves_an_empty_field_empty() {
        let d = filled(&Stored::default(), &Donor::default());
        assert_eq!(d, Donor::default());
        assert!(same(&Stored::default(), &d));
    }
}
