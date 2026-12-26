//! The donation receipt (`generate_donation_invoice`): one A4 page titled
//! "INVOICE", drawn with [`platform::pdf`] in base-14 Helvetica, with
//! Django's texts, boxes and bank details; "Rs." stands for "₹", which the
//! base-14 fonts lack.
//!
//! The invoice number keeps Django's `MUL<YYYYmmddHHMMSS>` (W5-DON-14) and
//! the date its `%d-%b-%y`, both from the donation's `created_at` (UTC, the
//! server's zone), so a replayed verify answers the same receipt.

mod layout;

use std::fmt::Write as _;

use chrono::NaiveDateTime;

pub use layout::pdf;

use crate::form::Donor;

/// What a receipt shows.
#[derive(Debug, Clone)]
pub struct Receipt<'a> {
    /// [`invoice_number`].
    pub invoice_number: String,
    /// [`date`].
    pub date: String,
    /// The donor, as this donation's notes named them.
    pub donor: &'a Donor,
    /// The amount in paise.
    pub paise: i64,
    /// The currency.
    pub currency: &'a str,
    /// The line under "Sponsorship-Mulearn" ([`one_time_label`], [`recurring_label`]).
    pub label: String,
    /// The remarks.
    pub remarks: &'static str,
}

/// The one-time remarks.
pub const REMARKS: &str = "Sponsorship for Mulearn";
/// The recurring remarks.
pub const RECURRING_REMARKS: &str = "Recurring Sponsorship for Mulearn";

/// `MUL<YYYYmmddHHMMSS>`.
///
/// ```
/// let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap().and_hms_opt(9, 4, 3).unwrap();
/// assert_eq!(donate::receipt::invoice_number(at), "MUL20261205090403");
/// assert_eq!(donate::receipt::date(at), "05-Dec-26");
/// ```
#[must_use]
pub fn invoice_number(at: NaiveDateTime) -> String {
    format!("MUL{}", at.format("%Y%m%d%H%M%S"))
}

/// `%d-%b-%y`.
#[must_use]
pub fn date(at: NaiveDateTime) -> String {
    at.format("%d-%b-%y").to_string()
}

/// Python's `str.title()` for ASCII text.
fn title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_letter = false;
    for c in text.chars() {
        out.extend(if after_letter { c.to_lowercase().collect::<Vec<_>>() } else { c.to_uppercase().collect() });
        after_letter = c.is_alphabetic();
    }
    out
}

/// Python's `str.capitalize()`.
pub(crate) fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |first| first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect())
}

/// `donation_type.replace('-', ' ').title() + ' Donation'`.
///
/// ```
/// assert_eq!(donate::receipt::one_time_label("one-time"), "One Time Donation");
/// assert_eq!(donate::receipt::recurring_label("monthly"), "Monthly Recurring Donation");
/// ```
#[must_use]
pub fn one_time_label(donation_type: &str) -> String {
    format!("{} Donation", title(&donation_type.replace('-', " ")))
}

/// `f'{donation_type.capitalize()} Recurring Donation'`.
#[must_use]
pub fn recurring_label(donation_type: &str) -> String {
    format!("{} Recurring Donation", capitalize(donation_type))
}

const ONES: [&str; 20] = [
    "",
    "One",
    "Two",
    "Three",
    "Four",
    "Five",
    "Six",
    "Seven",
    "Eight",
    "Nine",
    "Ten",
    "Eleven",
    "Twelve",
    "Thirteen",
    "Fourteen",
    "Fifteen",
    "Sixteen",
    "Seventeen",
    "Eighteen",
    "Nineteen",
];
const TENS: [&str; 10] = ["", "", "Twenty", "Thirty", "Forty", "Fifty", "Sixty", "Seventy", "Eighty", "Ninety"];

fn below_thousand(n: u64) -> String {
    // Each index is below the array's length by the range checks.
    #[allow(clippy::cast_possible_truncation)]
    let at = |i: u64| i as usize;
    if n < 20 {
        ONES[at(n)].to_owned()
    } else if n < 100 {
        let rest = if n.is_multiple_of(10) { String::new() } else { format!(" {}", ONES[at(n % 10)]) };
        format!("{}{rest}", TENS[at(n / 10)])
    } else {
        let rest = if n.is_multiple_of(100) { String::new() } else { format!(" {}", below_thousand(n % 100)) };
        format!("{} Hundred{rest}", ONES[at(n / 100)])
    }
}

fn indian(n: u64) -> String {
    let (unit, name) = match n {
        0..1_000 => return below_thousand(n),
        1_000..100_000 => (1_000, "Thousand"),
        100_000..10_000_000 => (100_000, "Lakh"),
        _ => (10_000_000, "Crore"),
    };
    let rest = n % unit;
    let tail = match (rest, unit) {
        (0, _) => String::new(),
        (r, 1_000) => format!(" {}", below_thousand(r)),
        (r, _) => format!(" {}", indian(r)),
    };
    format!("{} {name}{tail}", indian(n / unit))
}

/// `number_to_words`: the amount in Indian words, " Only" at the end.
///
/// ```
/// use donate::receipt::words;
/// assert_eq!(words(150_000_000), "Fifteen Lakh Only");
/// assert_eq!(words(123_456_789), "Twelve Lakh Thirty Four Thousand Five Hundred Sixty Seven and Eighty Nine Paise Only");
/// assert_eq!(words(0), "Zero");
/// ```
#[must_use]
pub fn words(paise: i64) -> String {
    if paise == 0 {
        return "Zero".to_owned();
    }
    let paise = paise.unsigned_abs();
    let mut out = indian(paise / 100);
    if !paise.is_multiple_of(100) {
        let _ = write!(out, " and {} Paise", indian(paise % 100));
    }
    out + " Only"
}

#[cfg(test)]
mod tests;
