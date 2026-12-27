//! Python's rules for parsed JSON values and text, where Django's answer
//! depends on them: truthiness, `str.strip()`, type names and `str()`/`repr()`
//! in messages that quote a value.

use std::fmt::Write as _;

use serde_json::Value;

#[path = "py_json.rs"]
mod json;
pub use json::{dumps, dumps_compact, float_repr};

/// Python's `str.isspace()` for one character: Unicode white space plus the
/// four separators `\x1c`–`\x1f`.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// Python's `str.strip()` with no argument.
///
/// ```
/// assert_eq!(platform::py::strip("\u{1f} a b\n"), "a b");
/// ```
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Python's `s[:n]`: the first `n` characters (code points, as MySQL counts
/// a `varchar` width).
///
/// ```
/// assert_eq!(platform::py::prefix("μLearn", 2), "μL");
/// assert_eq!(platform::py::prefix("ab", 5), "ab");
/// ```
pub fn prefix(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(at, _)| &s[..at])
}

/// Python truthiness of a JSON value.
///
/// ```
/// use platform::py::truthy;
/// use serde_json::json;
/// assert!(!truthy(&json!(0)) && !truthy(&json!("")) && !truthy(&json!({})));
/// assert!(truthy(&json!([0])) && truthy(&json!("0")));
/// ```
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// The Python type name of a parsed JSON value, as DRF's messages say it.
///
/// ```
/// assert_eq!(platform::py::type_name(&serde_json::json!(true)), "bool");
/// assert_eq!(platform::py::type_name(&serde_json::json!(1.5)), "float");
/// ```
pub fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Python `int(text)`: optional whitespace and sign, ASCII digits, single
/// underscores between digits. Numbers past `i128` saturate.
///
/// ```
/// use platform::py;
/// assert_eq!(py::int(" +1_000 "), Some(1000));
/// assert_eq!(py::int("-7"), Some(-7));
/// assert_eq!(py::int("1.5"), None);
/// assert_eq!(py::int(""), None);
/// ```
pub fn int(text: &str) -> Option<i128> {
    let t = text.trim();
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    let ok = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'_')
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__");
    if !ok {
        return None;
    }
    // Very long numbers saturate: they only ever mean "past the last page".
    Some(t.replace('_', "").parse::<i128>().unwrap_or(if t.starts_with('-') { i128::MIN } else { i128::MAX }))
}

/// Python's `str()` of a parsed JSON value, as DRF puts a value into a
/// message: a string as itself, `True`/`False`/`None`, lists and dicts in
/// their `repr` form.
///
/// ```
/// use platform::py::to_str;
/// use serde_json::json;
/// assert_eq!(to_str(&json!("x")), "x");
/// assert_eq!(to_str(&json!(["x", 1, true, null])), "['x', 1, True, None]");
/// assert_eq!(to_str(&json!({"a": "it's"})), r#"{'a': "it's"}"#);
/// ```
pub fn to_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => repr(other),
    }
}

/// Python's `repr()` of a parsed JSON value. Floats keep serde's spelling;
/// strings escape their quote, backslashes and every character Python does
/// not print (see [`is_printable`]).
///
/// ```
/// use platform::py::repr;
/// use serde_json::json;
/// assert_eq!(repr(&json!(["ai\u{2060}", "a\u{a0}b", "oké"])), r"['ai\u2060', 'a\xa0b', 'oké']");
/// ```
pub fn repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => repr_str(s),
        Value::Array(items) => format!("[{}]", items.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => {
            let pairs: Vec<String> = map.iter().map(|(k, v)| format!("{}: {}", repr_str(k), repr(v))).collect();
            format!("{{{}}}", pairs.join(", "))
        }
    }
}

/// Python's `str.isprintable()` for one character: the space, and every
/// character outside the general categories Cc, Cf, Cs, Co, Cn, Zl, Zp and
/// Zs (Unicode 16, as the `unicode-general-category` table has it; a
/// character assigned after the Unicode version of the Python running Django
/// is printable here and escaped there).
///
/// ```
/// use platform::py::is_printable;
/// assert!(is_printable(' ') && is_printable('é') && is_printable('😀'));
/// assert!(!is_printable('\u{a0}') && !is_printable('\u{2060}') && !is_printable('\u{e000}'));
/// ```
pub fn is_printable(c: char) -> bool {
    use unicode_general_category::{GeneralCategory as G, get_general_category};
    c == ' '
        || !matches!(
            get_general_category(c),
            G::Control
                | G::Format
                | G::Surrogate
                | G::PrivateUse
                | G::Unassigned
                | G::LineSeparator
                | G::ParagraphSeparator
                | G::SpaceSeparator
        )
}

/// Python's escape of a character it does not print: `\xNN` below U+0100,
/// `\uNNNN` below U+10000, else `\UNNNNNNNN`, in lower-case hex.
fn escape(out: &mut String, c: char) {
    let n = u32::from(c);
    let _ = match n {
        0..=0xff => write!(out, "\\x{n:02x}"),
        0x100..=0xffff => write!(out, "\\u{n:04x}"),
        _ => write!(out, "\\U{n:08x}"),
    };
}

fn repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if !is_printable(c) => escape(&mut out, c),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repr_escapes_what_python_does_not_print() {
        // Python 3.14 (Unicode 16): print(repr([...])) of the same values, one per non-printable category
        // (Cf, Zs, Co, Cc, Cn, Zl, Zp, and a supplementary Cf and Co), with printable ones beside them.
        let values = json!([
            "ai\u{2060}",
            "a\u{a0}b",
            "x\u{200b}y",
            "\u{feff}",
            "ok\u{e9}",
            "\u{1f600}",
            "\u{e000}",
            "\u{7}",
            "\u{ad}",
            "\u{f0000}",
            "\u{2028}",
            "\u{2029}",
            "\u{3000}",
            "\u{e0001}",
            "\u{10ffff}",
            "\u{378}",
            "it's",
            "\u{85}",
            "\u{ffff}",
            "\u{ff}"
        ]);
        let python = r#"['ai\u2060', 'a\xa0b', 'x\u200by', '\ufeff', 'oké', '😀', '\ue000', '\x07', '\xad', '\U000f0000', '\u2028', '\u2029', '\u3000', '\U000e0001', '\U0010ffff', '\u0378', "it's", '\x85', '\uffff', 'ÿ']"#;
        assert_eq!(repr(&values), python);
    }

    #[test]
    fn printable_is_the_space_and_the_visible_categories() {
        for c in [' ', 'a', 'é', '中', '😀', '\u{300}', '_', '€'] {
            assert!(is_printable(c), "{c:?}");
        }
        for c in ['\t', '\u{a0}', '\u{2000}', '\u{2028}', '\u{2029}', '\u{200e}', '\u{e000}', '\u{378}', '\u{85}'] {
            assert!(!is_printable(c), "{c:?}");
        }
    }

    #[test]
    fn truthiness() {
        for v in [json!(null), json!(false), json!(0), json!(0.0), json!(""), json!([]), json!({})] {
            assert!(!truthy(&v));
        }
        for v in [json!(true), json!(2), json!(-0.5), json!("x"), json!([0]), json!({"a": 0})] {
            assert!(truthy(&v));
        }
    }

    // Each expected string was printed by CPython's `str()`.
    #[test]
    fn python_str_of_json_values() {
        assert_eq!(to_str(&json!(5)), "5");
        assert_eq!(to_str(&json!(null)), "None");
        assert_eq!(to_str(&json!(false)), "False");
        assert_eq!(to_str(&json!([])), "[]");
        assert_eq!(to_str(&json!({})), "{}");
        assert_eq!(to_str(&json!(["a\"b"])), r#"['a"b']"#);
        assert_eq!(to_str(&json!(["a'b\"c"])), r#"['a\'b"c']"#);
        assert_eq!(to_str(&json!(["a\\b\n\u{1}"])), r"['a\\b\n\x01']");
        assert_eq!(to_str(&json!([["x"], {"k": [1, null]}])), "[['x'], {'k': [1, None]}]");
        assert_eq!(to_str(&json!(["é"])), "['é']");
    }

    #[test]
    fn strips_like_python() {
        assert_eq!(strip("\u{1c}\u{a0} x \u{2003}"), "x");
        assert_eq!(strip("\u{0} x"), "\u{0} x");
    }
}
