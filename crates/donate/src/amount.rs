//! Amounts: DRF's `DecimalField(max_digits=12, decimal_places=2)` read into
//! whole paise, and the texts Django printed from them.
//!
//! W5-DON-5: Django charged `int(float(amount) * 100)` paise, a paisa short
//! for amounts such as 1.15. Here the decimal is read exactly, so
//! `1.15` is 115 paise.

/// The most digits in all.
pub const MAX_DIGITS: usize = 12;
/// The most digits after the point.
pub const DECIMAL_PLACES: usize = 2;
/// DRF's limit on the text before it is read.
const MAX_STRING_LENGTH: usize = 1000;

/// DRF's `invalid` text.
pub const INVALID: &str = "A valid number is required.";

/// A decimal as Python's `Decimal` holds it: sign, digits without leading
/// zeros (at least one), and the exponent of the last digit.
#[derive(Debug, PartialEq, Eq)]
struct Decimal {
    negative: bool,
    digits: String,
    exponent: i64,
}

/// Digits with single underscores between them, as Python's `Decimal`
/// accepts them; `None` for anything else.
fn digits(text: &str) -> Option<String> {
    if text.starts_with('_') || text.ends_with('_') || text.contains("__") {
        return None;
    }
    let out: String = text.chars().filter(|c| *c != '_').collect();
    out.chars().all(|c| c.is_ascii_digit()).then_some(out)
}

/// Python's `Decimal(text)` for finite values; `None` when it is not a
/// number, or is NaN or infinite (DRF refuses both).
fn parse(text: &str) -> Option<Decimal> {
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exp) = match rest.find(['e', 'E']) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let (whole, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let (whole, frac) = (digits(whole)?, digits(frac)?);
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    let exp: i64 = match exp {
        None => 0,
        Some(e) => {
            let (minus, body) = match e.as_bytes().first() {
                Some(b'-') => (true, &e[1..]),
                Some(b'+') => (false, &e[1..]),
                _ => (false, e),
            };
            let body = digits(body).filter(|b| !b.is_empty())?;
            // A huge exponent only has to stay huge: it fails the digit count.
            let n = body.parse::<i64>().unwrap_or(i64::MAX / 4).min(i64::MAX / 4);
            if minus { -n } else { n }
        }
    };
    let all = format!("{whole}{frac}");
    let trimmed = all.trim_start_matches('0');
    let digits = if trimmed.is_empty() { "0".to_owned() } else { trimmed.to_owned() };
    let frac_len = i64::try_from(frac.len()).ok()?;
    Some(Decimal { negative, digits, exponent: exp - frac_len })
}

/// DRF's `DecimalField(max_digits=12, decimal_places=2)` on `text` (the
/// value as Python's `str`): the amount in paise, or DRF's message.
///
/// ```
/// use donate::amount::paise;
/// assert_eq!(paise("1.15"), Ok(115));
/// assert_eq!(paise(" 500000 "), Ok(50_000_000));
/// assert_eq!(paise("1e3"), Ok(100_000));
/// assert_eq!(paise("-2.5"), Ok(-250));
/// assert_eq!(paise("abc"), Err("A valid number is required.".into()));
/// assert_eq!(paise("1.155"), Err("Ensure that there are no more than 2 decimal places.".into()));
/// assert_eq!(paise("123456789012.5"), Err("Ensure that there are no more than 12 digits in total.".into()));
/// assert_eq!(paise("12345678901"), Err("Ensure that there are no more than 10 digits before the decimal point.".into()));
/// ```
///
/// # Errors
/// DRF's text for a value it refuses.
pub fn paise(text: &str) -> Result<i64, String> {
    let text = platform::py::strip(text);
    if text.chars().count() > MAX_STRING_LENGTH {
        return Err("String value too large.".into());
    }
    let d = parse(text).ok_or_else(|| INVALID.to_owned())?;
    let count = i64::try_from(d.digits.len()).unwrap_or(i64::MAX);
    let (total, whole, places) = if d.exponent >= 0 {
        (count.saturating_add(d.exponent), count.saturating_add(d.exponent), 0)
    } else if count > -d.exponent {
        (count, count + d.exponent, -d.exponent)
    } else {
        (-d.exponent, 0, -d.exponent)
    };
    let max_whole = (MAX_DIGITS - DECIMAL_PLACES) as i64;
    if total > MAX_DIGITS as i64 {
        return Err(format!("Ensure that there are no more than {MAX_DIGITS} digits in total."));
    }
    if places > DECIMAL_PLACES as i64 {
        return Err(format!("Ensure that there are no more than {DECIMAL_PLACES} decimal places."));
    }
    if whole > max_whole {
        return Err(format!("Ensure that there are no more than {max_whole} digits before the decimal point."));
    }
    // At most 12 digits and an exponent of at least -2: it fits.
    let coefficient: i64 = d.digits.parse().map_err(|_| INVALID.to_owned())?;
    let scale = u32::try_from(d.exponent + 2).map_err(|_| INVALID.to_owned())?;
    let value = coefficient * 10_i64.pow(scale);
    Ok(if d.negative { -value } else { value })
}

/// Python's `str(float(amount))` for an amount in paise: Django put it in
/// the Razorpay notes.
///
/// ```
/// use donate::amount::float_text;
/// assert_eq!(float_text(10_000), "100.0");
/// assert_eq!(float_text(115), "1.15");
/// assert_eq!(float_text(150), "1.5");
/// assert_eq!(float_text(-5), "-0.05");
/// ```
#[must_use]
pub fn float_text(paise: i64) -> String {
    let sign = if paise < 0 { "-" } else { "" };
    let (rupees, rest) = (paise.unsigned_abs() / 100, paise.unsigned_abs() % 100);
    let frac = match rest {
        0 => "0".to_owned(),
        r if r.is_multiple_of(10) => (r / 10).to_string(),
        r => format!("{r:02}"),
    };
    format!("{sign}{rupees}.{frac}")
}

/// The amount as a JSON number (Django's `float`).
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn float(paise: i64) -> f64 {
    // Amounts stay below 10^12 paise, well inside f64's exact integers.
    paise as f64 / 100.0
}

/// The amount as `DECIMAL(12,2)` text.
///
/// ```
/// assert_eq!(donate::amount::decimal_text(123_405), "1234.05");
/// assert_eq!(donate::amount::decimal_text(-7), "-0.07");
/// ```
#[must_use]
pub fn decimal_text(paise: i64) -> String {
    let sign = if paise < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", paise.unsigned_abs() / 100, paise.unsigned_abs() % 100)
}

/// Python's `f"{amount:,.2f}"`: thousands grouped by three.
///
/// ```
/// assert_eq!(donate::amount::grouped(123_456_789), "1,234,567.89");
/// assert_eq!(donate::amount::grouped(100_000), "1,000.00");
/// assert_eq!(donate::amount::grouped(5), "0.05");
/// ```
#[must_use]
pub fn grouped(paise: i64) -> String {
    let sign = if paise < 0 { "-" } else { "" };
    let rupees = (paise.unsigned_abs() / 100).to_string();
    let mut out = String::new();
    for (i, c) in rupees.chars().enumerate() {
        if i > 0 && (rupees.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}.{:02}", paise.unsigned_abs() % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_decimal_forms_are_read() {
        assert_eq!(paise("+5"), Ok(500));
        assert_eq!(paise(".5"), Ok(50));
        assert_eq!(paise("5."), Ok(500));
        assert_eq!(paise("1_000"), Ok(100_000));
        assert_eq!(paise("0.00"), Ok(0));
        assert_eq!(paise("000012.50"), Ok(1250));
        assert_eq!(paise("1.2E+2"), Ok(12_000));
        assert_eq!(paise("150e-2"), Ok(150));
        assert_eq!(paise("9999999999.99"), Ok(999_999_999_999));
    }

    #[test]
    fn what_python_refuses_is_refused() {
        for bad in
            ["", " ", ".", "e3", "1e", "1__0", "_1", "1_", "1.2.3", "--1", "NaN", "Infinity", "inf", "0x10", "1 0"]
        {
            assert_eq!(paise(bad), Err(INVALID.to_owned()), "{bad:?}");
        }
        assert_eq!(paise(&"1".repeat(1001)), Err("String value too large.".to_owned()));
    }

    #[test]
    fn digit_counts_follow_drf() {
        assert_eq!(paise("1e-3"), Err("Ensure that there are no more than 2 decimal places.".into()));
        assert_eq!(paise("0.001"), Err("Ensure that there are no more than 2 decimal places.".into()));
        assert_eq!(paise("1e10"), Err("Ensure that there are no more than 10 digits before the decimal point.".into()));
        assert_eq!(
            paise("1e99999999999999999999"),
            Err("Ensure that there are no more than 12 digits in total.".into())
        );
        assert_eq!(paise("1e-99999999999"), Err("Ensure that there are no more than 12 digits in total.".into()));
        assert_eq!(paise("1234567890.12"), Ok(123_456_789_012));
    }

    proptest::proptest! {
        #[test]
        fn every_stored_amount_reads_back(p in -999_999_999_999_i64..=999_999_999_999) {
            proptest::prop_assert_eq!(paise(&decimal_text(p)), Ok(p));
            proptest::prop_assert_eq!(paise(&float_text(p)), Ok(p));
            proptest::prop_assert_eq!(paise(&grouped(p).replace(',', "_")), Ok(p));
        }
    }

    #[test]
    fn texts_and_numbers() {
        assert_eq!(float_text(0), "0.0");
        assert_eq!(float_text(50_000_000), "500000.0");
        assert_eq!(float_text(101), "1.01");
        assert!((float(115) - 1.15).abs() < f64::EPSILON);
        assert_eq!(decimal_text(0), "0.00");
        assert_eq!(grouped(99_999), "999.99");
        assert_eq!(grouped(-123_456), "-1,234.56");
    }
}
