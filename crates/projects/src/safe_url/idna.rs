//! Python's `hostname.encode("idna")` (IDNA 2003, `encodings/idna.py`):
//! the ASCII form of a host, label by label, `None` where Python raises
//! `UnicodeError`.
//!
//! Nameprep is approximated: the RFC 3454 table B.1 characters are
//! removed, text is lowered (with B.2's `ß` → `ss` and final sigma),
//! NFKC-normalised, and the prohibited ranges of tables C.1.2 and C.2-C.9
//! refuse the label. The bidi rule and the unassigned-code-point check are
//! not applied, so a few hosts Python refuses get through to the label
//! and TLD checks; every host accepted still has an ASCII form of valid
//! DNS labels.

use unicode_normalization::UnicodeNormalization;

/// The label separators IDNA 2003 accepts in Unicode text.
const DOTS: [char; 4] = ['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'];

/// The ASCII form of `host` (`münchen.de` → `xn--mnchen-3ya.de`).
pub(super) fn to_ascii(host: &str) -> Option<String> {
    if host.is_ascii() {
        let labels: Vec<&str> = host.split('.').collect();
        let (last, init) = labels.split_last()?;
        let fits = |l: &&str| (1..64).contains(&l.len());
        return (init.iter().all(fits) && last.len() < 64).then(|| host.to_owned());
    }
    let mut labels: Vec<&str> = host.split(DOTS).collect();
    let trailing_dot = labels.last().is_some_and(|l| l.is_empty());
    if trailing_dot {
        labels.pop();
    }
    let mut out = labels.iter().map(|l| label_to_ascii(l)).collect::<Option<Vec<_>>>()?.join(".");
    if trailing_dot {
        out.push('.');
    }
    Some(out)
}

/// `ToASCII` of one label.
fn label_to_ascii(label: &str) -> Option<String> {
    let ascii = if label.is_ascii() {
        label.to_owned()
    } else {
        let prepared = nameprep(label)?;
        if prepared.is_ascii() {
            prepared
        } else {
            if prepared.starts_with("xn--") {
                return None;
            }
            format!("xn--{}", punycode(&prepared)?)
        }
    };
    (1..64).contains(&ascii.len()).then_some(ascii)
}

/// RFC 3454 table B.1: characters nameprep maps to nothing.
fn mapped_to_nothing(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{1806}' | '\u{180b}'..='\u{180d}' | '\u{200b}'..='\u{200d}' | '\u{2060}')
        || matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
}

/// The prohibited output of nameprep (tables C.1.2 and C.2 to C.9).
fn prohibited(c: char) -> bool {
    c.is_control()
        || c.is_whitespace()
        || matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}')
        || matches!(c, '\u{fdd0}'..='\u{fdef}' | '\u{fff9}'..='\u{fffd}' | '\u{2ff0}'..='\u{2ffb}')
        || matches!(c, '\u{340}' | '\u{341}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}')
        || matches!(c, '\u{206a}'..='\u{206f}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}' | '\u{6dd}' | '\u{70f}')
        || matches!(c, '\u{180e}' | '\u{200c}' | '\u{200d}' | '\u{2028}' | '\u{2029}' | '\u{2061}'..='\u{2063}')
        || (u32::from(c) & 0xfffe) == 0xfffe
}

/// Nameprep, approximated as the module notes say.
fn nameprep(label: &str) -> Option<String> {
    let mut folded = String::with_capacity(label.len());
    for c in label.chars().filter(|c| !mapped_to_nothing(*c)) {
        match c {
            'ß' => folded.push_str("ss"),
            'ς' => folded.push('σ'),
            c => folded.extend(c.to_lowercase()),
        }
    }
    let out: String = folded.nfkc().collect();
    (!out.chars().any(prohibited)).then_some(out)
}

const BASE: u32 = 36;
const T_MIN: u32 = 1;
const T_MAX: u32 = 26;
const SKEW: u32 = 38;
const DAMP: u32 = 700;
const INITIAL_BIAS: u32 = 72;
const INITIAL_N: u32 = 128;

/// RFC 3492 bias adaptation.
fn adapt(delta: u32, points: u32, first: bool) -> u32 {
    let mut delta = if first { delta / DAMP } else { delta / 2 };
    delta += delta / points;
    let mut k = 0;
    while delta > ((BASE - T_MIN) * T_MAX) / 2 {
        delta /= BASE - T_MIN;
        k += BASE;
    }
    k + (BASE - T_MIN + 1) * delta / (delta + SKEW)
}

/// The digit `d` (0..36) as `a-z0-9`.
fn digit(d: u32) -> char {
    let d = u8::try_from(d).unwrap_or(u8::MAX);
    char::from(if d < 26 { b'a' + d } else { b'0'.saturating_add(d - 26) })
}

/// RFC 3492 Punycode of `input` (Python's `str.encode("punycode")`);
/// `None` on overflow.
fn punycode(input: &str) -> Option<String> {
    let points: Vec<u32> = input.chars().map(u32::from).collect();
    let mut out: String = input.chars().filter(char::is_ascii).collect();
    let basic = u32::try_from(out.len()).ok()?;
    if basic > 0 {
        out.push('-');
    }
    let (mut code, mut delta, mut bias, mut handled) = (INITIAL_N, 0u32, INITIAL_BIAS, basic);
    while (handled as usize) < points.len() {
        let next = points.iter().copied().filter(|&point| point >= code).min()?;
        delta = delta.checked_add((next - code).checked_mul(handled + 1)?)?;
        code = next;
        for &point in &points {
            if point < code {
                delta = delta.checked_add(1)?;
            }
            if point == code {
                push_number(&mut out, delta, bias);
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        code = code.checked_add(1)?;
    }
    Some(out)
}

/// Appends `delta` as a generalized variable-length integer (RFC 3492 6.3).
fn push_number(out: &mut String, delta: u32, bias: u32) {
    let mut rest = delta;
    let mut step = BASE;
    loop {
        let threshold = if step <= bias {
            T_MIN
        } else if step >= bias + T_MAX {
            T_MAX
        } else {
            step - bias
        };
        if rest < threshold {
            break;
        }
        out.push(digit(threshold + (rest - threshold) % (BASE - threshold)));
        rest = (rest - threshold) / (BASE - threshold);
        step += BASE;
    }
    out.push(digit(rest));
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn punycode_matches_python() {
        assert_eq!(punycode("münchen").as_deref(), Some("mnchen-3ya"));
        assert_eq!(punycode("bücher").as_deref(), Some("bcher-kva"));
        assert_eq!(punycode("пример").as_deref(), Some("e1afmkfd"));
        assert_eq!(punycode("例え").as_deref(), Some("r8jz45g"));
        assert_eq!(punycode("abc").as_deref(), Some("abc-"));
    }

    #[test]
    fn hosts_encode_as_python_does() {
        assert_eq!(to_ascii("münchen.de").as_deref(), Some("xn--mnchen-3ya.de"));
        assert_eq!(to_ascii("straße.de").as_deref(), Some("strasse.de"));
        assert_eq!(to_ascii("пример。рф").as_deref(), Some("xn--e1afmkfd.xn--p1ai"));
        assert_eq!(to_ascii("bücher.de.").as_deref(), Some("xn--bcher-kva.de."));
        assert_eq!(to_ascii("ab\u{ad}c.de").as_deref(), Some("abc.de"), "soft hyphen maps to nothing");
        assert_eq!(to_ascii("github.com.").as_deref(), Some("github.com."), "an ASCII trailing dot is kept");
    }

    #[test]
    fn empty_long_or_prohibited_labels_fail() {
        assert_eq!(to_ascii("a..com"), None);
        assert_eq!(to_ascii(".github.com"), None);
        assert_eq!(to_ascii(&format!("{}.com", "a".repeat(64))), None);
        assert!(to_ascii(&format!("{}.com", "a".repeat(63))).is_some());
        assert_eq!(to_ascii("ü..de"), None);
        assert_eq!(to_ascii("x\u{e000}ü.de"), None, "private use");
        assert_eq!(to_ascii(&format!("{}ü.de", "a".repeat(60))), None, "too long once encoded");
        assert_eq!(to_ascii("xn--ü.de"), None, "an ACE prefix before encoding");
        assert_eq!(to_ascii(""), Some(String::new()));
    }

    #[test]
    fn digits_cover_the_alphabet() {
        let all: String = (0..36).map(digit).collect();
        assert_eq!(all, "abcdefghijklmnopqrstuvwxyz0123456789");
    }

    proptest! {
        #[test]
        fn every_encoding_is_ascii(s in "\\PC{1,12}") {
            if let Some(p) = punycode(&s) {
                prop_assert!(p.is_ascii());
            }
        }

        #[test]
        fn ascii_hosts_are_kept_as_they_are(s in "[a-z0-9-]{1,20}\\.[a-z]{2,5}") {
            prop_assert_eq!(to_ascii(&s), Some(s.clone()));
        }
    }
}
