//! Secret masking for everything the error log pages answer (W5-ERR-1):
//! the value of any key whose name contains `password`, `otp`, `token`,
//! `secret`, `code` or `key` (case-insensitive) becomes [`MASK`].
//!
//! [`mask_json`] walks a parsed `AUTH` or `BODY` value. [`Masker`] masks
//! text line by line, keeping its place across lines, for the file
//! downloads, the file view and the parsed text fields: `"key": value` and
//! `'key': value` pairs (a secret key's object or list has every value
//! masked), `key: value` words, and `key=value` pairs of a form or query
//! string.

use serde_json::Value;

/// What a secret value becomes.
pub const MASK: &str = "********";

/// The words that make a key secret.
const SECRET_WORDS: [&str; 6] = ["password", "otp", "token", "secret", "code", "key"];

/// Whether the value of key `key` is masked.
///
/// ```
/// use admin::error_log::mask::is_secret_key;
/// assert!(is_secret_key("password") && is_secret_key("newPassword") && is_secret_key("OTP"));
/// assert!(is_secret_key("access_token") && is_secret_key("api_key") && is_secret_key("invite_code"));
/// assert!(!is_secret_key("muid") && !is_secret_key("email") && !is_secret_key("auth"));
/// ```
pub fn is_secret_key(key: &str) -> bool {
    let key = key.to_lowercase();
    SECRET_WORDS.iter().any(|w| key.contains(w))
}

/// Masks the values of secret keys in `value`, at any depth; under a secret
/// key every scalar is masked and the shape is kept.
///
/// ```
/// use admin::error_log::mask::mask_json;
/// use serde_json::json;
/// let mut v = json!({"muid": "a@mulearn", "password": "x", "auth": {"refresh_token": 5, "ok": [1]},
///                    "secret": {"a": [1, null], "b": "c"}});
/// mask_json(&mut v);
/// assert_eq!(v, json!({"muid": "a@mulearn", "password": "********",
///                      "auth": {"refresh_token": "********", "ok": [1]},
///                      "secret": {"a": ["********", "********"], "b": "********"}}));
/// ```
pub fn mask_json(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, v) in map.iter_mut() {
                if is_secret_key(key) { mask_all(v) } else { mask_json(v) }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_json),
        _ => {}
    }
}

/// Masks every scalar in `value`.
fn mask_all(value: &mut Value) {
    match value {
        Value::Object(map) => map.values_mut().for_each(mask_all),
        Value::Array(items) => items.iter_mut().for_each(mask_all),
        v => *v = Value::String(MASK.to_owned()),
    }
}

/// Masks the secret values of `text`, one line after another.
///
/// ```
/// use admin::error_log::mask::mask_text;
/// assert_eq!(mask_text("{\n    \"otp\": 1234,\n    \"a\": \"b\"\n}"), "{\n    \"otp\": ********,\n    \"a\": \"b\"\n}");
/// ```
pub fn mask_text(text: &str) -> String {
    let mut masker = Masker::default();
    text.split_inclusive('\n').map(|line| masker.line(line)).collect()
}

/// A text masker that keeps its place across lines: how deep it is in
/// brackets, whether it is inside a secret key's value, and whether the
/// next value belongs to a secret key.
#[derive(Debug, Default, Clone)]
pub struct Masker {
    depth: usize,
    secret_from: Option<usize>,
    pending: bool,
}

/// The bytes that end a bare word.
fn ends_word(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b'"' | b'{' | b'}' | b'[' | b']' | b',' | b':')
}

/// The end of the quoted string starting at `start` (its closing quote
/// included; the line's end when it is not closed).
fn string_end(b: &[u8], start: usize) -> usize {
    let quote = b[start];
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            c if c == quote => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

/// Whether the token ending at `end` is a key: a `:` follows it.
fn is_key(b: &[u8], end: usize) -> bool {
    b[end..].iter().find(|c| **c != b' ' && **c != b'\t') == Some(&b':')
}

/// Whether `word` names a Python exception class (`KeyError: 'token'` is a
/// traceback line, not a key and its value).
///
/// ```
/// use admin::error_log::mask::is_exception_name;
/// assert!(is_exception_name("KeyError") && is_exception_name("TokenException"));
/// assert!(!is_exception_name("token") && !is_exception_name("api_key"));
/// ```
pub fn is_exception_name(word: &str) -> bool {
    ["Error", "Exception", "Warning"].iter().any(|s| word.ends_with(s))
}

/// `word` with the value of every secret `key=value` pair masked.
///
/// ```
/// use admin::error_log::mask::mask_pairs;
/// assert_eq!(mask_pairs("user=a&password=b&x"), "user=a&password=********&x");
/// assert_eq!(mask_pairs("/reset?token=abc"), "/reset?token=********");
/// assert_eq!(mask_pairs("plain"), "plain");
/// ```
pub fn mask_pairs(word: &str) -> String {
    if !word.contains('=') {
        return word.to_owned();
    }
    let parts: Vec<String> = word
        .split('&')
        .map(|part| match part.split_once('=') {
            Some((key, _)) if is_secret_key(key) => format!("{key}={MASK}"),
            _ => part.to_owned(),
        })
        .collect();
    parts.join("&")
}

impl Masker {
    /// Whether the next value is masked.
    fn masking(&self) -> bool {
        self.pending || self.secret_from.is_some()
    }

    /// `line` with its secret values masked.
    ///
    /// ```
    /// use admin::error_log::mask::Masker;
    /// let mut m = Masker::default();
    /// assert_eq!(m.line("{'password': 'x', 'muid': 'a'}"), "{'password': '********', 'muid': 'a'}");
    /// assert_eq!(m.line("  \"secret\": {"), "  \"secret\": {");
    /// assert_eq!(m.line("    \"a\": \"b\", \"c\": [1, true]"), "    \"a\": \"********\", \"c\": [********, ********]");
    /// assert_eq!(m.line("  },  \"user\": \"u\""), "  },  \"user\": \"u\"");
    /// assert_eq!(m.line("MESSAGE: Invalid token: abc"), "MESSAGE: Invalid token: ********");
    /// assert_eq!(m.line("don't touch=this but otp=1"), "don't touch=this but otp=********");
    /// ```
    pub fn line(&mut self, line: &str) -> String {
        let b = line.as_bytes();
        let mut out = String::with_capacity(line.len());
        let mut i = 0;
        // The last byte that was not a space: a single quote opens a string
        // only after one of these (or at the start).
        let mut prev: Option<u8> = None;
        while i < b.len() {
            let c = b[i];
            let quote = c == b'"' || (c == b'\'' && prev.is_none_or(|p| b"{[(,:= ".contains(&p)));
            if quote {
                let end = string_end(b, i);
                if is_key(b, end) {
                    let inner = if end > i + 1 && b[end - 1] == c { end - 1 } else { end };
                    self.pending = self.secret_from.is_none() && is_secret_key(&line[i + 1..inner]);
                    out.push_str(&line[i..end]);
                } else if self.masking() {
                    self.pending = false;
                    out.push(c as char);
                    out.push_str(MASK);
                    out.push(c as char);
                } else {
                    out.push_str(&line[i..end]);
                }
                prev = Some(c);
                i = end;
                continue;
            }
            match c {
                b'{' | b'[' => {
                    if self.pending {
                        self.secret_from = Some(self.depth);
                        self.pending = false;
                    }
                    self.depth += 1;
                }
                b'}' | b']' => {
                    self.depth = self.depth.saturating_sub(1);
                    if self.secret_from.is_some_and(|from| from >= self.depth) {
                        self.secret_from = None;
                    }
                }
                b',' => self.pending = false,
                _ => {}
            }
            if ends_word(c) {
                out.push(c as char);
                prev = Some(if c.is_ascii_whitespace() { b' ' } else { c });
                i += 1;
                continue;
            }
            let end = (i..b.len()).find(|&j| ends_word(b[j])).unwrap_or(b.len());
            let word = &line[i..end];
            if is_key(b, end) && !is_exception_name(word) {
                self.pending = self.secret_from.is_none() && is_secret_key(word);
                out.push_str(word);
            } else if self.masking() {
                self.pending = false;
                out.push_str(MASK);
            } else {
                out.push_str(&mask_pairs(word));
            }
            prev = Some(b[end - 1]);
            i = end;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn a_json_dump_is_masked_like_its_parsed_value() {
        let v = json!({"email": "a@b.c", "password": "hunter2", "nested": {"otp_code": "1234", "list": [{"api_key": "k"}]},
                       "token": {"access": "x", "deep": [1, {"y": false}]}, "after": "kept"});
        let text = serde_json::to_string_pretty(&v).unwrap();
        let masked = mask_text(&text);
        let mut walked = v.clone();
        mask_json(&mut walked);
        let quoted = masked
            .replace(&format!("\"{MASK}\""), "\u{1}")
            .replace(MASK, &format!("\"{MASK}\""))
            .replace('\u{1}', &format!("\"{MASK}\""));
        let parsed: Value = serde_json::from_str(&quoted).unwrap_or_else(|e| panic!("{e}: {masked}"));
        assert_eq!(parsed, walked);
        assert!(!masked.contains("hunter2") && masked.contains("kept"));
    }

    #[test]
    fn escaped_quotes_and_unclosed_strings_stay_inside_their_string() {
        let mut m = Masker::default();
        assert_eq!(
            m.line(r#"{"note": "say \"password\": x", "pin_code": "1\"2"}"#),
            r#"{"note": "say \"password\": x", "pin_code": "********"}"#
        );
        assert_eq!(m.line(r#""password": "unclosed"#), r#""password": "********""#);
    }

    #[test]
    fn a_secret_value_ends_with_its_bracket_or_comma() {
        let mut m = Masker::default();
        assert_eq!(m.line(r#"{"key": [1, [2]], "x": 3}"#), r#"{"key": [********, [********]], "x": 3}"#);
        assert_eq!(m.line(r#"{"token": null, "x": 3}"#), r#"{"token": ********, "x": 3}"#);
        assert_eq!(m.line("TYPE: KeyError"), "TYPE: KeyError");
        assert_eq!(m.line("KeyError: 'token'"), "KeyError: 'token'");
        assert_eq!(m.line("PATH: /api/v1/token/refresh/"), "PATH: /api/v1/token/refresh/");
    }

    proptest! {
        #[test]
        fn no_secret_value_survives(secret in "[a-z]{8,12}", key in "(password|otp|token|secret|code|key|newPassword)") {
            let v = json!({"user": {"muid": "m@mulearn", key.clone(): secret.clone()}, "list": [{key.clone(): [secret.clone()]}]});
            let compact = serde_json::to_string(&v).unwrap();
            let pretty = serde_json::to_string_pretty(&v).unwrap();
            let form = format!("a=1&{key}={secret}");
            prop_assert!(!mask_text(&compact).contains(&secret));
            prop_assert!(!mask_text(&pretty).contains(&secret));
            prop_assert!(!mask_text(&form).contains(&secret));
            let mut walked = v;
            mask_json(&mut walked);
            prop_assert!(!walked.to_string().contains(&secret));
        }

        #[test]
        fn text_without_secret_keys_is_unchanged(text in "[a-z0-9 ,.{}\\[\\]\"/_-]{0,60}") {
            prop_assert_eq!(mask_text(&text), text);
        }
    }
}
