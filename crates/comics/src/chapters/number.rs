//! A chapter's number: DRF's `DecimalField(max_digits=6, decimal_places=2)`
//! (the model's `chapter_number`), read without a decimal type: the text is
//! checked the way Python's `Decimal` and DRF's `validate_precision` check
//! it, and kept as hundredths.

use serde_json::Value;

/// DRF's message for text that is not a number.
pub const INVALID: &str = "A valid number is required.";

/// The serializer's own check (`validate_chapter_number`).
pub const NEGATIVE: &str = "Chapter number must not be negative.";

/// Digits the column holds.
const MAX_DIGITS: usize = 6;

/// Digits after the point the column holds.
const PLACES: i64 = 2;

/// A number of the `decimal(6,2)` column, in hundredths.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Number(pub i64);

impl Number {
    /// The text DRF sends and MySQL stores: two places, no exponent.
    ///
    /// ```
    /// use comics::chapters::number::Number;
    /// assert_eq!(Number(150).text(), "1.50");
    /// assert_eq!(Number(-5).text(), "-0.05");
    /// assert_eq!(Number(0).text(), "0.00");
    /// ```
    pub fn text(self) -> String {
        let sign = if self.0 < 0 { "-" } else { "" };
        let n = self.0.unsigned_abs();
        format!("{sign}{}.{:02}", n / 100, n % 100)
    }
}

/// The digits and exponent of a Python `Decimal` literal: an optional
/// sign, digits with at most one point, an optional `e`/`E` exponent.
fn decimal_parts(text: &str) -> Option<(bool, String, i64)> {
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exp) = match rest.find(['e', 'E']) {
        Some(at) => (&rest[..at], rest[at + 1..].parse::<i64>().ok()?),
        None => (rest, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let exponent = exp.checked_sub(i64::try_from(fraction.len()).ok()?)?;
    let trimmed = digits.trim_start_matches('0');
    Some((negative, if trimmed.is_empty() { "0".to_owned() } else { trimmed.to_owned() }, exponent))
}

/// DRF's `validate_precision` on the digits and exponent, then the value.
fn precise(negative: bool, digits: &str, exponent: i64) -> Result<Number, String> {
    let len = i64::try_from(digits.len()).map_err(|_| INVALID.to_owned())?;
    let (total, whole, places) = if exponent >= 0 {
        (len.saturating_add(exponent), len.saturating_add(exponent), 0)
    } else if len > exponent.saturating_neg() {
        (len, len + exponent, exponent.saturating_neg())
    } else {
        (exponent.saturating_neg(), 0, exponent.saturating_neg())
    };
    let max = i64::try_from(MAX_DIGITS).unwrap_or(6);
    if total > max {
        return Err(format!("Ensure that there are no more than {MAX_DIGITS} digits in total."));
    }
    if places > PLACES {
        return Err(format!("Ensure that there are no more than {PLACES} decimal places."));
    }
    if whole > max - PLACES {
        return Err(format!("Ensure that there are no more than {} digits before the decimal point.", max - PLACES));
    }
    let mantissa: i64 = digits.parse().map_err(|_| INVALID.to_owned())?;
    let scale = u32::try_from(exponent + PLACES).map_err(|_| INVALID.to_owned())?;
    let hundredths = mantissa * 10i64.pow(scale);
    Ok(Number(if negative { -hundredths } else { hundredths }))
}

/// A sent `chapter_number`: DRF's field messages, then "must not be
/// negative".
///
/// ```
/// use comics::chapters::number::{Number, read};
/// use serde_json::json;
/// assert_eq!(read(&json!("1.5")), Ok(Number(150)));
/// assert_eq!(read(&json!(2)), Ok(Number(200)));
/// assert_eq!(read(&json!(" 0.25 ")), Ok(Number(25)));
/// assert_eq!(read(&json!("1e2")), Ok(Number(10000)));
/// assert_eq!(read(&json!("x")).unwrap_err(), "A valid number is required.");
/// assert_eq!(read(&json!("1.234")).unwrap_err(), "Ensure that there are no more than 2 decimal places.");
/// assert_eq!(read(&json!("12345")).unwrap_err(), "Ensure that there are no more than 4 digits before the decimal point.");
/// assert_eq!(read(&json!("-1")).unwrap_err(), "Chapter number must not be negative.");
/// ```
///
/// # Errors
/// The field's message.
pub fn read(value: &Value) -> Result<Number, String> {
    if value.is_null() {
        return Err(platform::form::NULL.to_owned());
    }
    let text = platform::py::to_str(value);
    let text = platform::py::strip(&text);
    if text.chars().count() > 1000 {
        return Err("String value too large.".to_owned());
    }
    let (negative, digits, exponent) = decimal_parts(text).ok_or_else(|| INVALID.to_owned())?;
    let number = precise(negative, &digits, exponent)?;
    if number.0 < 0 {
        return Err(NEGATIVE.to_owned());
    }
    Ok(number)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn python_decimal_literals() {
        assert_eq!(decimal_parts("001.50"), Some((false, "150".into(), -2)));
        assert_eq!(decimal_parts("-.5"), Some((true, "5".into(), -1)));
        assert_eq!(decimal_parts("1."), Some((false, "1".into(), 0)));
        assert_eq!(decimal_parts("0.00"), Some((false, "0".into(), -2)));
        assert_eq!(decimal_parts("2E-1"), Some((false, "2".into(), -1)));
        assert_eq!(decimal_parts(""), None);
        assert_eq!(decimal_parts("."), None);
        assert_eq!(decimal_parts("1.2.3"), None);
        assert_eq!(decimal_parts("1e"), None);
        assert_eq!(decimal_parts("nan"), None);
    }

    #[test]
    fn precision_follows_drf() {
        assert_eq!(read(&json!("9999.99")), Ok(Number(999_999)));
        assert_eq!(read(&json!("0.05")), Ok(Number(5)));
        assert_eq!(read(&json!("-0")), Ok(Number(0)), "negative zero is not negative");
        assert!(read(&json!("99999.99")).unwrap_err().contains("6 digits in total"));
        assert!(read(&json!("1e9223372036854775807")).unwrap_err().contains("6 digits in total"), "no overflow");
        assert!(read(&json!("1e-9223372036854775807")).is_err());
        assert!(read(&json!("0.001")).unwrap_err().contains("2 decimal places"));
        assert!(read(&json!("1e4")).unwrap_err().contains("4 digits before"));
        assert_eq!(read(&json!(1.5)), Ok(Number(150)), "JSON numbers too");
    }

    #[test]
    fn non_numbers() {
        assert_eq!(read(&json!(true)).unwrap_err(), INVALID);
        assert_eq!(read(&json!("")).unwrap_err(), INVALID);
        assert_eq!(read(&json!(null)).unwrap_err(), "This field may not be null.");
        assert_eq!(read(&json!("1".repeat(1001))).unwrap_err(), "String value too large.");
        assert_eq!(read(&json!("-2.5")).unwrap_err(), NEGATIVE);
    }

    #[test]
    fn text_round_trips() {
        for n in [0, 1, 99, 100, 123_456] {
            assert_eq!(read(&json!(Number(n).text())), Ok(Number(n)));
        }
    }
}
