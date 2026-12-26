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
/// strings escape their quote, backslashes and control characters.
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
            // `is_control` is Unicode's Cc: all below U+0100, as `\xNN`.
            c if c.is_control() => {
                let _ = write!(out, "\\x{:02x}", u32::from(c));
            }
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
