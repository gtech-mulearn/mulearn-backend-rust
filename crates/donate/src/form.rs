//! The three request forms (`OrderSerializer`, `SubscriptionSerializer`,
//! `BankTransferSerializer`): strict, DRF's texts, errors by field in the
//! serializers' order.
//!
//! W5-DON-6: `name` and `company` are at most 100 characters and `email`
//! 200 (the donor columns; Django allowed 255 and failed after the payment),
//! `address` at most 16,383 (a `TEXT` column) and `currency` 10. W5-DON-8:
//! a subscription is `monthly` or `yearly`.

use platform::form::{
    Body, CharSpec, Errors, INVALID_URL, NULL, REQUIRED, boolean_field, char_field, email_ok, http_url_ok,
};
use serde_json::Value;

use crate::amount;

/// The donation types an order or bank transfer may name.
pub const TYPES: [&str; 3] = ["one-time", "monthly", "yearly"];
/// The types a subscription may name (W5-DON-8).
pub const RECURRING: [&str; 2] = ["monthly", "yearly"];
/// The smallest bank transfer, in paise.
pub const BANK_MIN: i64 = 50_000_000;
/// Below [`BANK_MIN`].
pub const BANK_SMALL: &str = "Bank transfer is only available for amounts >= ₹5,00,000";
/// The widest address (`TEXT`, four bytes a character).
pub const ADDRESS_MAX: usize = 16_383;

/// The donor's fields, as given (absent ones empty).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Donor {
    /// `name`.
    pub name: String,
    /// `email`.
    pub email: String,
    /// `phone_number`.
    pub phone_number: String,
    /// `pan_number`.
    pub pan_number: String,
    /// `address`.
    pub address: String,
    /// `company`.
    pub company: String,
    /// `is_organisation`.
    pub is_organisation: bool,
}

/// An order or a subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payment {
    /// The amount in paise.
    pub paise: i64,
    /// `currency`.
    pub currency: String,
    /// The donor.
    pub donor: Donor,
    /// `donation_name`, empty when absent.
    pub donation_name: String,
    /// One of [`TYPES`].
    pub donation_type: &'static str,
}

/// A bank transfer pledge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bank {
    /// The amount in paise, at least [`BANK_MIN`].
    pub paise: i64,
    /// The donor.
    pub donor: Donor,
    /// `donation_name`, empty when absent.
    pub donation_name: String,
    /// One of [`TYPES`].
    pub donation_type: &'static str,
    /// `proof_url`, as given.
    pub proof_url: Option<String>,
    /// `reference_code`.
    pub reference_code: String,
}

/// The order and subscription fields.
pub const PAYMENT_FIELDS: [&str; 11] = [
    "amount",
    "currency",
    "name",
    "donation_name",
    "email",
    "phone_number",
    "pan_number",
    "address",
    "company",
    "donation_type",
    "is_organisation",
];

/// The bank transfer fields.
pub const BANK_FIELDS: [&str; 12] = [
    "amount",
    "name",
    "donation_name",
    "email",
    "phone_number",
    "pan_number",
    "address",
    "company",
    "donation_type",
    "is_organisation",
    "proof_url",
    "reference_code",
];

/// DRF's `max_length` text.
fn too_long(max: usize) -> String {
    format!("Ensure this field has no more than {max} characters.")
}

/// A `CharField` under `key`: required or optional (blank allowed), never
/// null, trimmed; empty when absent.
fn text(body: &Body, e: &mut Errors, key: &str, max: Option<usize>, required: bool) -> String {
    let Some(v) = body.get(key) else {
        if required {
            e.add(key, REQUIRED);
        }
        return String::new();
    };
    let spec = CharSpec { max_length: max, allow_null: false, allow_blank: !required, trim: true };
    char_field(v, &spec).map_or_else(
        |m| {
            e.add(key, m);
            String::new()
        },
        Option::unwrap_or_default,
    )
}

/// `amount`: required, a decimal ([`amount::paise`]).
fn amount_of(body: &Body, e: &mut Errors) -> i64 {
    match body.get("amount") {
        None => e.add("amount", REQUIRED),
        Some(Value::Null) => e.add("amount", NULL),
        Some(v @ (Value::String(_) | Value::Number(_))) => match amount::paise(&platform::py::to_str(v)) {
            Ok(p) => return p,
            Err(m) => e.add("amount", m),
        },
        Some(_) => e.add("amount", amount::INVALID),
    }
    0
}

/// `email`: required, a valid address of at most 200 characters.
fn email_of(body: &Body, e: &mut Errors) -> String {
    let value = text(body, e, "email", None, true);
    if !value.is_empty() {
        if value.chars().count() > 200 {
            e.add("email", too_long(200));
        }
        if !email_ok(&value) {
            e.add("email", "Enter a valid email address.");
        }
    }
    value
}

/// A `ChoiceField` among `choices` under `key`, `default` when absent
/// (`None`: required).
fn choice(
    body: &Body,
    e: &mut Errors,
    key: &str,
    choices: &[&'static str],
    default: Option<&'static str>,
) -> &'static str {
    let fallback = default.unwrap_or(choices[0]);
    match body.get(key) {
        None => {
            if default.is_none() {
                e.add(key, REQUIRED);
            }
            fallback
        }
        Some(Value::Null) => {
            e.add(key, NULL);
            fallback
        }
        Some(v) => {
            let given = platform::py::to_str(v);
            choices.iter().copied().find(|c| *c == given).unwrap_or_else(|| {
                e.add(key, format!("\"{given}\" is not a valid choice."));
                fallback
            })
        }
    }
}

/// The donor's fields, `donation_name` among them in the serializers'
/// order; `donation_type` is read between `company` and `is_organisation`.
fn donor(
    body: &Body,
    e: &mut Errors,
    types: &[&'static str],
    default: Option<&'static str>,
) -> (Donor, String, &'static str) {
    let name = text(body, e, "name", Some(100), true);
    let donation_name = text(body, e, "donation_name", Some(100), false);
    let email = email_of(body, e);
    let phone_number = text(body, e, "phone_number", Some(20), false);
    let pan_number = text(body, e, "pan_number", Some(10), false);
    let address = text(body, e, "address", Some(ADDRESS_MAX), false);
    let company = text(body, e, "company", Some(100), false);
    let donation_type = choice(body, e, "donation_type", types, default);
    let is_organisation = match body.get("is_organisation") {
        None => false,
        Some(v) => boolean_field(v, false).map_or_else(
            |m| {
                e.add("is_organisation", m);
                false
            },
            Option::unwrap_or_default,
        ),
    };
    let d = Donor { name, email, phone_number, pan_number, address, company, is_organisation };
    (d, donation_name, donation_type)
}

/// Strict fields first, alone.
fn strict(body: &Body, fields: &[&str]) -> Result<(), Errors> {
    match body.shape_errors().or_else(|| body.unknown_fields(fields)) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// An order (`recurring` false) or a subscription.
///
/// # Errors
/// The field errors.
pub fn payment(body: &Body, recurring: bool) -> Result<Payment, Errors> {
    strict(body, &PAYMENT_FIELDS)?;
    let mut e = Errors::default();
    let paise = amount_of(body, &mut e);
    let currency = match body.get("currency") {
        None => "INR".to_owned(),
        Some(_) => text(body, &mut e, "currency", Some(10), true),
    };
    let (types, default): (&[&'static str], _) = if recurring { (&RECURRING, None) } else { (&TYPES, Some(TYPES[0])) };
    let (donor, donation_name, donation_type) = donor(body, &mut e, types, default);
    if e.is_empty() { Ok(Payment { paise, currency, donor, donation_name, donation_type }) } else { Err(e) }
}

/// A bank transfer.
///
/// # Errors
/// The field errors.
pub fn bank(body: &Body) -> Result<Bank, Errors> {
    strict(body, &BANK_FIELDS)?;
    let mut e = Errors::default();
    let paise = amount_of(body, &mut e);
    if paise < BANK_MIN && !e.0.contains_key("amount") {
        e.add("amount", BANK_SMALL);
    }
    let (donor, donation_name, donation_type) = donor(body, &mut e, &TYPES, Some(TYPES[0]));
    let proof_url = body.get("proof_url").map(|_| text(body, &mut e, "proof_url", Some(2000), false));
    if proof_url.as_deref().is_some_and(|u| !u.is_empty() && !http_url_ok(u)) {
        e.add("proof_url", INVALID_URL);
    }
    let reference_code = text(body, &mut e, "reference_code", Some(50), true);
    if e.is_empty() {
        Ok(Bank { paise, donor, donation_name, donation_type, proof_url, reference_code })
    } else {
        Err(e)
    }
}

#[cfg(test)]
mod tests;
