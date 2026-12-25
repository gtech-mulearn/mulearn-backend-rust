//! Django's `slugify` (`django.utils.text.slugify`, `allow_unicode=False`),
//! shared by every slug the port makes: events, companies and muComics.

use unicode_normalization::UnicodeNormalization;

use crate::py::is_space;

/// Django's `slugify`: NFKD, ASCII only, lower case; anything but word
/// characters, spaces and hyphens dropped; runs of spaces and hyphens made
/// one hyphen; `-` and `_` trimmed from both ends. A text with no ASCII
/// letter or digit gives `""`.
///
/// ```
/// use platform::slug::slugify;
/// assert_eq!(slugify("  Héllo,  World -- 2026_ "), "hello-world-2026");
/// assert_eq!(slugify("Café -- Déjà_vu"), "cafe-deja_vu");
/// assert_eq!(slugify("μLearn"), "learn");
/// assert_eq!(slugify("മലയാളം"), "");
/// ```
pub fn slugify(text: &str) -> String {
    let ascii: String = text.nfkd().filter(char::is_ascii).collect::<String>().to_ascii_lowercase();
    let kept = ascii.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || is_space(*c));
    let mut out = String::with_capacity(ascii.len());
    let mut gap = false;
    for c in kept {
        if c == '-' || is_space(c) {
            gap = true;
        } else {
            if gap {
                out.push('-');
            }
            gap = false;
            out.push(c);
        }
    }
    if gap {
        out.push('-');
    }
    out.trim_matches(['-', '_']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn follows_django() {
        assert_eq!(slugify("Hello World"), "hello-world");
        assert_eq!(slugify("A1-B2"), "a1-b2");
        assert_eq!(slugify("a_b"), "a_b");
        assert_eq!(slugify("Ünïcödé"), "unicode");
        assert_eq!(slugify("a!@#b"), "ab");
        assert_eq!(slugify(""), "");
        assert_eq!(slugify("---"), "");
    }

    #[test]
    fn spaces_and_hyphens_collapse_and_ends_trim() {
        assert_eq!(slugify("a \t- b"), "a-b");
        assert_eq!(slugify("--a--b--"), "a-b");
        assert_eq!(slugify("--a--b__"), "a-b");
        assert_eq!(slugify("__a__"), "a");
        assert_eq!(slugify("_a_"), "a");
        assert_eq!(slugify("a -"), "a");
    }

    #[test]
    fn python_separators_count_as_spaces() {
        assert_eq!(slugify("a\u{1c}b"), "a-b");
        assert_eq!(slugify("a\u{1f}b"), "a-b");
        assert_eq!(slugify("a\x0bb\x0cc"), "a-b-c");
    }

    proptest! {
        #[test]
        fn slugs_are_clean(text in ".{0,40}") {
            let s = slugify(&text);
            prop_assert!(s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'));
            prop_assert!(!s.starts_with(['-', '_']) && !s.ends_with(['-', '_']) && !s.contains("--"));
            prop_assert_eq!(slugify(&s), s.clone());
        }
    }
}
