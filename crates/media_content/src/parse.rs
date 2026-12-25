//! Text the write serializers parse with Python's `strptime`: the Office
//! Hours date (`%d/%m/%Y`), every show's time (`%H:%M`, then `%H:%M:%S`)
//! and the episodes' zone (`ChoiceField`).
//!
//! `strptime` matches the whole text against its regular expressions and
//! then builds the value, so "31/02/2025" matches and is still refused.
//! Only ASCII digits are read: Python's `\d` also takes other scripts'
//! digits (W4-MED-11).

use chrono::{NaiveDate, NaiveTime};

/// The Office Hours date error.
pub const DMY_WRONG: &str = "Invalid date format. Expected DD/MM/YYYY (e.g. 27/06/2025).";

/// The `TimeField` error.
pub const TIME_WRONG: &str = "Time has wrong format. Use one of these formats instead: hh:mm, hh:mm:ss.";

/// The episodes' `DateField` error.
pub const YMD_WRONG: &str = "Date has wrong format. Use one of these formats instead: YYYY-MM-DD.";

/// `MediaContent.Zone`'s stored values.
pub const ZONES: [&str; 3] = ["NORTH", "CENTRAL", "SOUTH"];

fn digit(b: u8) -> bool {
    b.is_ascii_digit()
}

/// strptime `%d`: `3[01]|[12]\d|0[1-9]|[1-9]| [1-9]`.
fn day(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    let ok = match b {
        [b'3', b'0' | b'1'] | [b'1' | b'2', _] | [b'0', b'1'..=b'9'] => digit(b[1]),
        [b'1'..=b'9'] | [b' ', b'1'..=b'9'] => true,
        _ => false,
    };
    ok.then(|| s.trim_start().parse().ok()).flatten()
}

/// strptime `%m`: `1[0-2]|0[1-9]|[1-9]`.
fn month(s: &str) -> Option<u32> {
    let ok = matches!(s.as_bytes(), [b'1', b'0'..=b'2'] | [b'0', b'1'..=b'9'] | [b'1'..=b'9']);
    ok.then(|| s.parse().ok()).flatten()
}

/// strptime `%H`: `2[0-3]|[01]\d|\d`.
fn hour(s: &str) -> Option<u32> {
    let ok = match s.as_bytes() {
        [b'2', b'0'..=b'3'] | [b'0' | b'1', b'0'..=b'9'] => true,
        [d] => digit(*d),
        _ => false,
    };
    ok.then(|| s.parse().ok()).flatten()
}

/// strptime `%M` (`[0-5]\d|\d`), and `%S` (`6[01]|[0-5]\d|\d`) whose 60 and
/// 61 match but make no time.
fn sixty(s: &str, leap: bool) -> Option<u32> {
    let ok = match s.as_bytes() {
        [b'0'..=b'5', b'0'..=b'9'] => true,
        [b'6', b'0' | b'1'] => leap,
        [d] => digit(*d),
        _ => false,
    };
    ok.then(|| s.parse().ok()).flatten()
}

/// `datetime.strptime(text, "%d/%m/%Y").date()`.
///
/// ```
/// use media_content::parse::dmy_date;
/// assert_eq!(dmy_date("27/06/2025").unwrap().to_string(), "2025-06-27");
/// assert_eq!(dmy_date("7/6/2025").unwrap().to_string(), "2025-06-07");
/// assert_eq!(dmy_date("31/02/2025"), None);
/// assert_eq!(dmy_date("2025-06-27"), None);
/// assert_eq!(dmy_date("27/06/25"), None);
/// assert_eq!(dmy_date("00/06/2025"), None);
/// assert_eq!(dmy_date("01/01/0000"), None);
/// ```
pub fn dmy_date(text: &str) -> Option<NaiveDate> {
    let mut parts = text.split('/');
    let (d, m, y) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || y.len() != 4 || !y.bytes().all(digit) {
        return None;
    }
    let year: i32 = y.parse().ok().filter(|y| *y >= 1)?;
    NaiveDate::from_ymd_opt(year, month(m)?, day(d)?)
}

/// DRF's `TimeField(input_formats=['%H:%M', '%H:%M:%S'])` on text.
///
/// ```
/// use media_content::parse::time_of_day;
/// assert_eq!(time_of_day("9:05").unwrap().to_string(), "09:05:00");
/// assert_eq!(time_of_day("23:59:59").unwrap().to_string(), "23:59:59");
/// assert_eq!(time_of_day("24:00"), None);
/// assert_eq!(time_of_day("10:30:60"), None);
/// assert_eq!(time_of_day("10:30 "), None);
/// assert_eq!(time_of_day("10"), None);
/// ```
pub fn time_of_day(text: &str) -> Option<NaiveTime> {
    let parts: Vec<&str> = text.split(':').collect();
    let (h, m, s) = match parts.as_slice() {
        [h, m] => (hour(h)?, sixty(m, false)?, 0),
        [h, m, s] => (hour(h)?, sixty(m, false)?, sixty(s, true)?),
        _ => return None,
    };
    NaiveTime::from_hms_opt(h, m, s)
}

/// The `ChoiceField` error for `shown` (Python's `str()` of the value).
///
/// ```
/// assert_eq!(media_content::parse::not_a_choice("west"), "\"west\" is not a valid choice.");
/// ```
pub fn not_a_choice(shown: &str) -> String {
    format!("\"{shown}\" is not a valid choice.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike as _;
    use proptest::prelude::*;

    #[test]
    fn days_and_months_take_strptimes_spellings() {
        for (text, want) in [("1", 1), ("09", 9), ("10", 10), ("29", 29), ("30", 30), ("31", 31), (" 5", 5)] {
            assert_eq!(day(text), Some(want), "{text}");
        }
        for text in ["0", "00", "32", "39", "40", " 0", "  5", "5 ", "-1", "+1", "", "123"] {
            assert_eq!(day(text), None, "{text}");
        }
        for (text, want) in [("1", 1), ("01", 1), ("9", 9), ("10", 10), ("12", 12)] {
            assert_eq!(month(text), Some(want), "{text}");
        }
        for text in ["0", "00", "13", "20", " 1", "", "001"] {
            assert_eq!(month(text), None, "{text}");
        }
    }

    #[test]
    fn hours_minutes_and_seconds_take_strptimes_spellings() {
        assert_eq!((hour("0"), hour("07"), hour("19"), hour("23")), (Some(0), Some(7), Some(19), Some(23)));
        assert_eq!((hour("24"), hour("30"), hour(""), hour("123")), (None, None, None, None));
        assert_eq!((sixty("5", false), sixty("59", false), sixty("60", false)), (Some(5), Some(59), None));
        assert_eq!((sixty("60", true), sixty("61", true), sixty("62", true)), (Some(60), Some(61), None));
        assert_eq!(time_of_day("10:30:61"), None, "61 matches %S but is no time");
        assert_eq!(time_of_day("7:5:3").unwrap().to_string(), "07:05:03");
        assert_eq!(time_of_day("10:30:00:00"), None);
        assert_eq!(time_of_day("10:3x"), None);
        assert_eq!(time_of_day(""), None);
    }

    #[test]
    fn a_dmy_date_needs_three_parts_and_four_year_digits() {
        assert_eq!(dmy_date("29/02/2024").unwrap().to_string(), "2024-02-29");
        assert_eq!(dmy_date("29/02/2025"), None);
        assert_eq!(dmy_date(" 5/06/2025").unwrap().to_string(), "2025-06-05");
        for text in ["27/06/2025/1", "27/06", "27-06-2025", "27/06/20255", "27/06/ 2025", "", "//"] {
            assert_eq!(dmy_date(text), None, "{text}");
        }
    }

    proptest! {
        #[test]
        fn every_real_date_reads_back_from_its_dmy_text(days in 0i64..3_000_000) {
            let date = NaiveDate::from_ymd_opt(1, 1, 1).unwrap() + chrono::Duration::days(days);
            prop_assume!(date.year_ce().1 <= 9999);
            prop_assert_eq!(dmy_date(&date.format("%d/%m/%Y").to_string()), Some(date));
        }

        #[test]
        fn every_time_reads_back_with_and_without_seconds(h in 0u32..24, m in 0u32..60, s in 0u32..60) {
            let t = NaiveTime::from_hms_opt(h, m, s).unwrap();
            prop_assert_eq!(time_of_day(&t.format("%H:%M:%S").to_string()), Some(t));
            prop_assert_eq!(time_of_day(&format!("{h}:{m}")), NaiveTime::from_hms_opt(h, m, 0));
        }

        #[test]
        fn parsers_never_panic(text in "\\PC{0,14}") {
            let _ = (dmy_date(&text), time_of_day(&text));
        }
    }
}
