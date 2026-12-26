//! What a verify reads from Razorpay's notes, and the answer it builds.
//!
//! The one-time verify reads the notes of the payment's order, which
//! `order/` wrote (Django read the payment's own notes, which Checkout need
//! not repeat); the recurring one reads the subscription's. W5-DON-1: the
//! notes must carry a `donation_type` this server writes, else the payment
//! is not a donation and the verify fails. W5-DON-6: the donor fields are
//! cut to the donor columns' widths, never refused after the payment.

use serde_json::{Map, Value, json};

use crate::form::{ADDRESS_MAX, Donor, RECURRING, TYPES};
use crate::store::Stored;

/// Which verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `verify/`: an order's payment.
    OneTime,
    /// `subscription/verify/`: a subscription's first payment.
    Recurring,
}

/// The donation the notes describe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notes {
    /// The donor, as the notes name them.
    pub donor: Donor,
    /// `donation_type`.
    pub donation_type: String,
    /// `donation_name` (W5-DON-7), empty when absent.
    pub donation_name: String,
}

/// The note `key` as text, at most `max` characters; empty when absent.
fn note(notes: &Map<String, Value>, key: &str, max: usize) -> String {
    let text = match notes.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(v) => platform::py::to_str(v),
    };
    text.chars().take(max).collect()
}

impl Notes {
    /// The notes of an order (`Kind::OneTime`) or a subscription, or `None`
    /// when they carry no donation type this server writes.
    ///
    /// ```
    /// use donate::verify::notes::{Kind, Notes};
    /// let order = serde_json::json!({"name": "A", "email": "a@b.org", "donation_type": "one-time",
    ///     "is_organisation": "True"});
    /// let n = Notes::read(&order, Kind::OneTime).unwrap();
    /// assert_eq!((n.donor.name.as_str(), n.donor.is_organisation), ("A", true));
    /// assert_eq!(Notes::read(&order, Kind::Recurring), None, "one-time is no subscription");
    /// assert_eq!(Notes::read(&serde_json::json!([]), Kind::OneTime), None, "Razorpay's empty notes");
    /// ```
    #[must_use]
    pub fn read(notes: &Value, kind: Kind) -> Option<Self> {
        let notes = notes.as_object()?;
        let (types, prefix): (&[&str], &str) = match kind {
            Kind::OneTime => (&TYPES, ""),
            Kind::Recurring => (&RECURRING, "donor_"),
        };
        let donation_type = notes.get("donation_type").and_then(Value::as_str).filter(|t| types.contains(t))?;
        let field = |key: &str, max: usize| note(notes, &format!("{prefix}{key}"), max);
        let donor = Donor {
            name: field("name", 100),
            email: field("email", 200),
            phone_number: field("phone_number", 20),
            pan_number: field("pan_number", 10),
            address: field("address", ADDRESS_MAX),
            company: note(notes, "company", 100),
            is_organisation: notes.get("is_organisation").and_then(Value::as_str) == Some("True"),
        };
        Some(Self { donor, donation_type: donation_type.to_owned(), donation_name: note(notes, "donation_name", 100) })
    }
}

/// The verify's answer: Django's keys in Django's order.
///
/// ```
/// use donate::verify::notes::{Answer, Kind, Notes};
/// let notes = Notes::read(&serde_json::json!({"name": "A", "email": "e", "company": "Co",
///     "donation_type": "one-time"}), Kind::OneTime).unwrap();
/// let stored = donate::store::Stored { id: "d".into(), paise: 150, currency: "INR".into(),
///     payment_method: "upi".into(), donation_type: "one-time".into(),
///     created_at: chrono::NaiveDateTime::default() };
/// let a = Answer { kind: Kind::OneTime, payment_id: "pay_1", source_id: "order_1", status: None };
/// let v = a.build(&stored, &notes, "PDF", "MUL1");
/// let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
/// assert_eq!(keys, ["Amount", "Currency", "payment_id", "Payment_method", "Name", "Email", "Company",
///     "invoice_pdf", "invoice_number"]);
/// assert_eq!(v["Amount"], 1.5);
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Answer<'a> {
    /// Which verify.
    pub kind: Kind,
    /// The payment id.
    pub payment_id: &'a str,
    /// The order or subscription id.
    pub source_id: &'a str,
    /// The subscription's status (recurring only).
    pub status: Option<&'a str>,
}

impl Answer<'_> {
    /// The answer for `stored`, described by `notes`, with its receipt.
    #[must_use]
    pub fn build(&self, stored: &Stored, notes: &Notes, invoice_pdf: &str, invoice_number: &str) -> Value {
        let d = &notes.donor;
        let mut out = Map::new();
        out.insert("Amount".into(), json!(crate::amount::float(stored.paise)));
        out.insert("Currency".into(), json!(stored.currency));
        out.insert("payment_id".into(), json!(self.payment_id));
        let method = match (self.kind, stored.payment_method.as_str()) {
            (Kind::Recurring, "") => "N/A",
            (_, m) => m,
        };
        if self.kind == Kind::Recurring {
            out.insert("subscription_id".into(), json!(self.source_id));
        }
        out.insert("Payment_method".into(), json!(method));
        out.insert("Name".into(), json!(d.name));
        out.insert("Email".into(), json!(d.email));
        if self.kind == Kind::Recurring {
            out.insert("Donation_Type".into(), json!(stored.donation_type));
            out.insert("Status".into(), json!(self.status.unwrap_or_default()));
        }
        for (key, value) in [
            ("Company", &d.company),
            ("Phone Number", &d.phone_number),
            ("PAN number", &d.pan_number),
            ("Address", &d.address),
        ] {
            if !value.is_empty() {
                out.insert(key.into(), json!(value));
            }
        }
        out.insert("invoice_pdf".into(), json!(invoice_pdf));
        out.insert("invoice_number".into(), json!(invoice_number));
        Value::Object(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(method: &str) -> Stored {
        Stored {
            id: "d".into(),
            paise: 100_000,
            currency: "INR".into(),
            payment_method: method.into(),
            donation_type: "monthly".into(),
            created_at: chrono::NaiveDateTime::default(),
        }
    }

    #[test]
    fn subscription_notes_take_the_donor_prefix_and_are_cut_to_the_columns() {
        let notes = json!({"donor_name": "N".repeat(120), "donor_email": "a@b.org", "donor_pan_number": "ABCDE12345XYZ",
            "company": "C", "donation_type": "monthly", "donation_name": 7, "name": "ignored"});
        let n = Notes::read(&notes, Kind::Recurring).unwrap();
        assert_eq!((n.donor.name.chars().count(), n.donor.pan_number.as_str()), (100, "ABCDE12345"));
        assert_eq!((n.donor.email.as_str(), n.donor.company.as_str(), n.donation_name.as_str()), ("a@b.org", "C", "7"));
        assert!(!n.donor.is_organisation);
        assert_eq!(Notes::read(&json!({"donation_type": "weekly"}), Kind::OneTime), None);
        assert_eq!(Notes::read(&json!({"donation_type": 1}), Kind::OneTime), None);
        assert_eq!(Notes::read(&json!({"name": "x"}), Kind::OneTime), None);
    }

    #[test]
    fn the_recurring_answer_names_the_subscription() {
        let notes = Notes::read(
            &json!({"donor_name": "A", "donor_email": "e", "donor_phone_number": "9", "donor_address": "Addr",
                    "donor_pan_number": "P", "donation_type": "monthly"}),
            Kind::Recurring,
        )
        .unwrap();
        let a = Answer { kind: Kind::Recurring, payment_id: "pay", source_id: "sub", status: Some("active") };
        let v = a.build(&stored(""), &notes, "X", "MUL2");
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "Amount",
                "Currency",
                "payment_id",
                "subscription_id",
                "Payment_method",
                "Name",
                "Email",
                "Donation_Type",
                "Status",
                "Phone Number",
                "PAN number",
                "Address",
                "invoice_pdf",
                "invoice_number"
            ]
        );
        assert_eq!(
            (&v["Payment_method"], &v["Status"], &v["Amount"]),
            (&json!("N/A"), &json!("active"), &json!(1000.0))
        );
        let one = Answer { kind: Kind::OneTime, payment_id: "pay", source_id: "order", status: None };
        assert_eq!(one.build(&stored(""), &notes, "X", "M")["Payment_method"], "");
    }
}
