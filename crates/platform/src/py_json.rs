//! Python's `json.dumps` with its defaults, for text Django stored that
//! way: `", "` and `": "` between items, every character outside printable
//! ASCII escaped (`ensure_ascii`), floats as Python's `repr`; and with
//! `separators=(",", ":")` ([`dumps_compact`]), as signed JWT parts are.

use std::fmt::Write as _;

use serde_json::{Number, Value};

/// `json.dumps(v)`.
///
/// ```
/// use platform::py::dumps;
/// use serde_json::json;
/// assert_eq!(dumps(&json!([{"muid": "a@mulearn", "n": 1}])), r#"[{"muid": "a@mulearn", "n": 1}]"#);
/// assert_eq!(dumps(&json!({"t": "café ☕"})), r#"{"t": "caf\u00e9 \u2615"}"#);
/// ```
pub fn dumps(v: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, v, PYTHON);
    out
}

/// `json.dumps(v, separators=(",", ":"))`: no spaces, still `ensure_ascii`.
///
/// ```
/// use platform::py::dumps_compact;
/// use serde_json::json;
/// assert_eq!(dumps_compact(&json!({"kid": "k\u{e9}", "n": [1, 2]})), r#"{"kid":"k\u00e9","n":[1,2]}"#);
/// ```
pub fn dumps_compact(v: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, v, (",", ":"));
    out
}

/// Python's default separators: between items, and after a key.
const PYTHON: (&str, &str) = (", ", ": ");

fn write_value(out: &mut String, v: &Value, seps: (&str, &str)) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(n)),
        Value::String(s) => write_str(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(seps.0);
                }
                write_value(out, x, seps);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (k, x)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(seps.0);
                }
                write_str(out, k);
                out.push_str(seps.1);
                write_value(out, x, seps);
            }
            out.push('}');
        }
    }
}

fn number(n: &Number) -> String {
    match n.as_f64().filter(|_| n.is_f64()) {
        Some(f) => float_repr(f),
        None => n.to_string(),
    }
}

/// Python's `repr()` of a finite float: the shortest digits that read
/// back the same, in positional form for exponents -4 to 15, else as
/// `1.5e+16` / `1e-05`.
///
/// ```
/// use platform::py::float_repr;
/// assert_eq!(float_repr(1.0), "1.0");
/// assert_eq!(float_repr(-0.5), "-0.5");
/// assert_eq!(float_repr(1e16), "1e+16");
/// assert_eq!(float_repr(0.0001), "0.0001");
/// assert_eq!(float_repr(1.5e-5), "1.5e-05");
/// ```
pub fn float_repr(f: f64) -> String {
    let sci = format!("{f:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (sign, mantissa) = mantissa.strip_prefix('-').map_or(("", mantissa), |m| ("-", m));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let mut out = String::from(sign);
    if !(-4..16).contains(&exp) {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let _ = write!(out, "e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.unsigned_abs());
    } else if exp < 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat(exp.unsigned_abs() as usize - 1));
        out.push_str(&digits);
    } else {
        let point = exp as usize + 1;
        if digits.len() > point {
            out.push_str(&digits[..point]);
            out.push('.');
            out.push_str(&digits[point..]);
        } else {
            out.push_str(&digits);
            out.push_str(&"0".repeat(point - digits.len()));
            out.push_str(".0");
        }
    }
    out
}

fn write_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            c => {
                let mut units = [0_u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    // Each expected string was printed by CPython 3.12's `json.dumps`.
    #[test]
    fn matches_python_json_dumps() {
        assert_eq!(dumps(&json!(null)), "null");
        assert_eq!(
            dumps(&json!([true, false, null, -3, 18_446_744_073_709_551_615_u64])),
            "[true, false, null, -3, 18446744073709551615]"
        );
        assert_eq!(dumps(&json!([])), "[]");
        assert_eq!(dumps(&json!({})), "{}");
        assert_eq!(dumps(&json!({"b": 1, "a": [1.5, 2.0]})), r#"{"b": 1, "a": [1.5, 2.0]}"#);
        assert_eq!(dumps(&json!("q\"b\\s/\n\r\t\u{8}\u{c}\u{1}\u{7f}")), r#""q\"b\\s/\n\r\t\b\f\u0001\u007f""#);
        assert_eq!(dumps(&json!("😀")), r#""\ud83d\ude00""#);
        assert_eq!(dumps(&json!({"é": "x"})), r#"{"\u00e9": "x"}"#);
    }

    #[test]
    fn floats_read_as_python_repr() {
        for (f, want) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (100.0, "100.0"),
            (123.456, "123.456"),
            (1_234_567_890_123_456.0, "1234567890123456.0"),
            (12_345_678_901_234_567.0, "1.2345678901234568e+16"),
            (0.001, "0.001"),
            (0.00012, "0.00012"),
            (0.000_012, "1.2e-05"),
            (1e100, "1e+100"),
            (-2.5e-300, "-2.5e-300"),
            (0.1 + 0.2, "0.30000000000000004"),
        ] {
            assert_eq!(float_repr(f), want, "{f}");
        }
    }
}
