//! Django's `check_alumni_status` (`utils/utils.py:75-83`): a membership is
//! an alumnus's when its graduation year is four digits and before this
//! year (UTC, as Django's `now()`). Users' admin and organisation links and
//! the college change share it.

use chrono::Datelike;

/// Whether `graduation_year` is a four-digit year before `this_year`.
///
/// Python's `re.match(r'^[0-9]{4}$', ...)` also accepts one trailing
/// newline, and `int()` then ignores it; so does this.
///
/// ```
/// use platform::alumni::is_alumni_in;
/// assert!(is_alumni_in(Some("2020"), 2026));
/// assert!(is_alumni_in(Some("2020\n"), 2026));
/// assert!(!is_alumni_in(Some("2026"), 2026));
/// assert!(!is_alumni_in(Some("20201"), 2026));
/// assert!(!is_alumni_in(Some(" 2020"), 2026));
/// assert!(!is_alumni_in(None, 2026));
/// ```
pub fn is_alumni_in(graduation_year: Option<&str>, this_year: i32) -> bool {
    let Some(text) = graduation_year else { return false };
    let digits = text.strip_suffix('\n').unwrap_or(text);
    digits.len() == 4
        && digits.bytes().all(|b| b.is_ascii_digit())
        && digits.parse::<i32>().is_ok_and(|year| year < this_year)
}

/// [`is_alumni_in`] for the current UTC year.
pub fn is_alumni(graduation_year: Option<&str>) -> bool {
    is_alumni_in(graduation_year, chrono::Utc::now().year())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_year_is_alumni_and_this_year_is_not() {
        let year = chrono::Utc::now().year();
        assert!(is_alumni(Some(&(year - 1).to_string())));
        assert!(!is_alumni(Some(&year.to_string())));
        assert!(!is_alumni(Some("")));
        assert!(!is_alumni(Some("२०२०")), "only ASCII digits, as Python's [0-9]");
    }
}
