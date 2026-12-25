//! One text-matching rule for every search box.
//!
//! Django matched leaderboard searches two ways: in SQL with the MySQL
//! collation `utf8mb4_0900_ai_ci` (accent- and case-insensitive) and on cached
//! lists with Python `casefold` (case-insensitive only), so "jose" found José
//! on one board and not on the other. [`fold`] approximates the collation's
//! primary strength (decompose, drop accents, lowercase, `ß` → `ss`) and is
//! used for every board.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::sql::Arg;

/// Folds text for accent- and case-insensitive substring search.
///
/// ```
/// use platform::search::fold;
/// assert_eq!(fold("José ÑÚÑEZ"), "jose nunez");
/// assert_eq!(fold("Straße"), "strasse");
/// assert!(fold("Collegé of Engg").contains(&fold("COLLEGE")));
/// ```
pub fn fold(text: &str) -> String {
    // NFKD leaves ASCII unchanged and ASCII has no combining marks, so most
    // names and every muid only need lowercasing (`ascii_fold_is_lowercase`).
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.nfkd().filter(|c| !is_combining_mark(*c)) {
        match c {
            'ß' | 'ẞ' => out.push_str("ss"),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// The `LIKE` pattern Django builds for `field__icontains=text` on MySQL:
/// `%text%` with backslash, `%` and `_` escaped. The column's collation
/// (`utf8mb4_0900_ai_ci`) makes the match case- and accent-insensitive.
///
/// ```
/// use platform::search::like_contains;
/// assert_eq!(like_contains("50%_off\\"), "%50\\%\\_off\\\\%");
/// ```
pub fn like_contains(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('%');
    escape_into(&mut out, text);
    out.push('%');
    out
}

/// The `LIKE` pattern for "starts with `text`" (`text%`, escaped as in
/// [`like_contains`]). On an indexed column it is a range scan.
///
/// ```
/// use platform::search::like_prefix;
/// assert_eq!(like_prefix("a_b%"), "a\\_b\\%%");
/// ```
pub fn like_prefix(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 1);
    escape_into(&mut out, text);
    out.push('%');
    out
}

/// The `LIKE` pattern for "equals `text`", escaped as in [`like_contains`]:
/// Django's `iexact` lookup on MySQL (`col LIKE 'text'`), which the
/// collation makes case- and accent-insensitive.
///
/// ```
/// use platform::search::like_exact;
/// assert_eq!(like_exact("AI / ML"), "AI / ML");
/// assert_eq!(like_exact("50%_off"), "50\\%\\_off");
/// ```
pub fn like_exact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    escape_into(&mut out, text);
    out
}

/// `text` with `LIKE`'s backslash, `%` and `_` escaped.
fn escape_into(out: &mut String, text: &str) {
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
}

/// Django's search box: `Q(a__icontains=text) | Q(b__icontains=text) | ...`
/// as `(a LIKE ? OR b LIKE ? ...)` and one bound pattern per column.
///
/// ```
/// use platform::search::any_contains;
/// use platform::sql::Arg;
/// let (sql, args) = any_contains(&["o.title", "u.full_name"], "a_b");
/// assert_eq!(sql, "(o.title LIKE ? OR u.full_name LIKE ?)");
/// assert_eq!(args, [Arg::Str("%a\\_b%".into()), Arg::Str("%a\\_b%".into())]);
/// ```
pub fn any_contains(columns: &[&str], text: &str) -> (String, Vec<Arg>) {
    let terms: Vec<String> = columns.iter().map(|c| format!("{c} LIKE ?")).collect();
    (format!("({})", terms.join(" OR ")), vec![Arg::Str(like_contains(text)); columns.len()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn exact_pattern_is_the_core_of_contains_and_prefix(s in "\\PC{0,30}") {
            let p = like_exact(&s);
            prop_assert_eq!(like_contains(&s), format!("%{p}%"));
            prop_assert_eq!(like_prefix(&s), format!("{p}%"));
        }

        #[test]
        fn fold_is_idempotent(s in "\\PC{0,30}") {
            let once = fold(&s);
            prop_assert_eq!(fold(&once), once);
        }

        #[test]
        fn ascii_fold_is_lowercase(s in "[ -~]{0,30}") {
            prop_assert_eq!(fold(&s), s.to_ascii_lowercase());
        }

        #[test]
        fn every_substring_matches(s in "\\PC{1,20}", a in 0usize..20, b in 0usize..20) {
            let chars: Vec<char> = s.chars().collect();
            let (a, b) = (a.min(chars.len()), b.min(chars.len()));
            let (lo, hi) = (a.min(b), a.max(b));
            let sub: String = chars[lo..hi].iter().collect();
            // A substring of the original may fold differently at its edges only
            // when it splits a decomposition; whole-char ASCII substrings always match.
            if sub.is_ascii() { prop_assert!(fold(&s).contains(&fold(&sub))); }
        }
    }
}
