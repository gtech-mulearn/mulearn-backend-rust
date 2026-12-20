//! The copy versions of an engagement rule (Django's `validate_variants`).
//!
//! The Python engine fills a version with `str.format`, so a version is
//! checked with the same parser (`string.Formatter().parse`, CPython's
//! `MarkupIterator`): a stray brace, an unknown placeholder or a format
//! spec is refused before it can reach a phone.

use platform::py;
use serde_json::{Map, Value};

use super::defaults::{NO_TASKS_PLACEHOLDERS, placeholders};

/// At most this many versions per rule.
pub const MAX_VARIANTS: usize = 10;
const MAX_TITLE: usize = 40;
const MAX_BODY: usize = 100;
const FIELDS: [&str; 5] = ["key", "title", "body", "body_no_tasks", "voice"];

/// One replacement field of a template.
#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    /// The text before `!` or `:` (`""` for `{}`).
    pub name: String,
    /// A conversion (`!r`) or a non-empty format spec follows the name.
    pub decorated: bool,
}

/// The replacement fields of `template`, or `None` where Python's parser
/// raises `ValueError`.
///
/// ```
/// use notify::push::config::variants::{Field, fields};
/// let f = |n: &str, d| Field { name: n.into(), decorated: d };
/// assert_eq!(fields("{a} and {{b}} {c!r} {d:>3} {e:}"), Some(vec![f("a", false), f("c", true), f("d", true), f("e", false)]));
/// assert_eq!(fields("{x[}]}"), Some(vec![f("x[}]", false)]));
/// assert_eq!(fields("{a!r:} {b:{c}} }}{{"), Some(vec![f("a", true), f("b", true)]));
/// for bad in ["{", "}", "a}b", "{a", "{a!}", "{a!rx}", "{a{b}", "{a:{b}"] {
///     assert_eq!(fields(bad), None, "{bad}");
/// }
/// ```
pub fn fields(template: &str) -> Option<Vec<Field>> {
    let s: Vec<char> = template.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        i += 1;
        if c != '{' && c != '}' {
            continue;
        }
        if s.get(i) == Some(&c) {
            i += 1; // `{{` or `}}`: a literal brace
            continue;
        }
        if c == '}' || i == s.len() {
            return None; // a single `}`, or `{` at the end
        }
        let (field, next) = field(&s, i)?;
        out.push(field);
        i = next;
    }
    Some(out)
}

/// CPython's `parse_field` from just after `{`: the field and where the
/// text continues.
fn field(s: &[char], mut i: usize) -> Option<(Field, usize)> {
    let start = i;
    let mut end = None;
    while i < s.len() {
        let c = s[i];
        i += 1;
        match c {
            '{' => return None,
            '[' => {
                while i < s.len() && s[i] != ']' {
                    i += 1;
                }
            }
            '}' | ':' | '!' => {
                end = Some(c);
                break;
            }
            _ => {}
        }
    }
    let name_end = if end.is_some() { i - 1 } else { i };
    let name: String = s[start..name_end].iter().collect();
    match end {
        Some('}') => Some((Field { name, decorated: false }, i)),
        Some(c @ ('!' | ':')) => {
            let mut converted = false;
            if c == '!' {
                if i >= s.len() {
                    return None;
                }
                converted = true;
                i += 1;
                if i < s.len() {
                    let next = s[i];
                    i += 1;
                    if next == '}' {
                        return Some((Field { name, decorated: true }, i));
                    }
                    if next != ':' {
                        return None;
                    }
                }
            }
            let spec_start = i;
            let mut depth = 1;
            while i < s.len() {
                match s[i] {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some((Field { name, decorated: converted || i > spec_start }, i + 1));
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            None
        }
        _ => None,
    }
}

/// `_placeholder_error`: the first problem with `template`'s fields.
fn placeholder_error(place: &str, template: &str, allowed: &[&str]) -> Option<String> {
    let Some(fields) = fields(template) else {
        return Some(format!("{place} has a stray {{ or }}. Write {{{{ or }}}} for a literal brace."));
    };
    for f in fields {
        if !allowed.contains(&f.name.as_str()) {
            let mut names: Vec<&str> = allowed.to_vec();
            names.sort_unstable();
            let names: Vec<String> = names.iter().map(|p| format!("{{{p}}}")).collect();
            return Some(format!(
                "{place} uses {{{}}}, which this rule doesn't have. It can use {}.",
                f.name,
                names.join(", ")
            ));
        }
        if f.decorated {
            return Some(format!("{place}: write {{{}}} with nothing after the name.", f.name));
        }
    }
    None
}

/// `_text_error`: text of 1 to `limit` characters, not only spaces.
fn text_error(place: &str, value: Option<&Value>, limit: usize) -> Option<String> {
    match value {
        Some(Value::String(s)) if !py::strip(s).is_empty() && s.chars().count() <= limit => None,
        _ => Some(format!("{place} must be text of 1 to {limit} characters.")),
    }
}

fn key_ok(key: &str) -> bool {
    (1..=16).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// An error message for `rule`'s versions, or `None` when they are valid.
///
/// ```
/// use notify::push::config::variants::validate;
/// use serde_json::json;
/// let v = |title: &str| json!([{"key": "a", "title": title, "body": "b"}]);
/// assert_eq!(validate("STREAK_RESCUE", &v("{days} to {days_plus_one}")), None);
/// assert_eq!(validate("STREAK_RESCUE", &v("{{literal}} braces")), None);
/// assert_eq!(
///     validate("STREAK_RESCUE", &v("{count}")).as_deref(),
///     Some("STREAK_RESCUE.a title uses {count}, which this rule doesn't have. It can use {days}, {days_plus_one}.")
/// );
/// assert_eq!(validate("NOPE", &v("x")).as_deref(), Some("Unknown rule: NOPE."));
/// ```
pub fn validate(rule: &str, variants: &Value) -> Option<String> {
    let Some(allowed) = placeholders(rule) else { return Some(format!("Unknown rule: {rule}.")) };
    let list = match variants {
        Value::Array(list) if (1..=MAX_VARIANTS).contains(&list.len()) => list,
        _ => return Some(format!("{rule} needs a list of 1 to {MAX_VARIANTS} versions.")),
    };
    let mut seen: Vec<&str> = Vec::new();
    for (i, v) in list.iter().enumerate() {
        let n = i + 1;
        let Value::Object(v) = v else { return Some(format!("{rule} version {n} must be an object.")) };
        let key = match v.get("key") {
            Some(Value::String(k)) if key_ok(k) => k.as_str(),
            _ => {
                return Some(format!(
                    "{rule} version {n}: the key must be 1 to 16 lowercase letters, digits or underscores."
                ));
            }
        };
        if seen.contains(&key) {
            return Some(format!("{rule} has two versions with the key {key}."));
        }
        seen.push(key);
        if let Some(error) = version_error(rule, key, v, allowed) {
            return Some(error);
        }
    }
    None
}

/// The checks of one version after its key.
fn version_error(rule: &str, key: &str, v: &Map<String, Value>, allowed: &[&str]) -> Option<String> {
    let place = format!("{rule}.{key}");
    let mut unknown: Vec<&String> = v.keys().filter(|k| !FIELDS.contains(&k.as_str())).collect();
    unknown.sort_unstable();
    if let Some(first) = unknown.first() {
        return Some(format!("{place} has an unknown field: {first}."));
    }
    let mut checks = vec![("title", MAX_TITLE, allowed), ("body", MAX_BODY, allowed)];
    if rule == "COMEBACK" {
        checks.push(("body_no_tasks", MAX_BODY, NO_TASKS_PLACEHOLDERS));
    } else if v.get("body_no_tasks").is_some_and(|x| !x.is_null()) {
        return Some(format!("{place}: body_no_tasks is only for COMEBACK."));
    }
    for (name, limit, names) in checks {
        let at = format!("{place} {name}");
        let value = v.get(name);
        if let Some(error) = text_error(&at, value, limit)
            .or_else(|| placeholder_error(&at, value.and_then(Value::as_str).unwrap_or_default(), names))
        {
            return Some(error);
        }
    }
    match v.get("voice") {
        None | Some(Value::Null | Value::String(_)) => None,
        Some(_) => Some(format!("{place} voice must be text.")),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::defaults::RULES;
    use super::*;

    fn version(extra: &Value) -> Value {
        let mut v = json!({"key": "a", "title": "Keep {days}", "body": "b"});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        json!([v])
    }

    #[test]
    fn the_default_copy_is_valid() {
        for (rule, cfg) in RULES.as_object().unwrap() {
            assert_eq!(validate(rule, &cfg["variants"]), None, "{rule}");
        }
    }

    #[test]
    fn keys_lengths_counts_and_fields_are_checked() {
        let s = "STREAK_RESCUE";
        for bad in [
            json!([]),
            json!("x"),
            json!([1]),
            version(&json!({"key": "A"})),
            version(&json!({"key": "k".repeat(17)})),
            version(&json!({"title": "x".repeat(41)})),
            version(&json!({"body": " "})),
            version(&json!({"body": 5})),
            version(&json!({"extra": 1})),
            version(&json!({"voice": 3})),
            version(&json!({"body_no_tasks": "x"})),
            version(&json!({"title": "{days!r}"})),
            version(&json!({"title": "{days:>3}"})),
            version(&json!({"title": "{"})),
            json!([{"key": "a", "title": "t", "body": "b"}, {"key": "a", "title": "t", "body": "b"}]),
        ] {
            assert!(validate(s, &bad).is_some(), "{bad}");
        }
        let ten: Vec<Value> = (0..10).map(|i| json!({"key": format!("v{i}"), "title": "t", "body": "b"})).collect();
        assert_eq!(validate(s, &Value::Array(ten)), None);
        let long = version(&json!({"key": "k".repeat(16), "title": "x".repeat(40), "body": "y".repeat(100)}));
        assert_eq!(validate(s, &long), None);
        assert_eq!(validate(s, &version(&json!({"voice": "playful", "body_no_tasks": null}))), None);
        assert_eq!(validate(s, &version(&json!({"title": "{days:}"}))), None);
    }

    #[test]
    fn comeback_needs_its_no_tasks_line_and_only_days_there() {
        let v = |body_no_tasks: Value| json!([{"key": "a", "title": "Back", "body": "{count} new", "body_no_tasks": body_no_tasks}]);
        assert!(validate("COMEBACK", &json!([{"key": "a", "title": "Back", "body": "{count} new"}])).is_some());
        assert_eq!(validate("COMEBACK", &v(json!("{days} days"))), None);
        assert!(validate("COMEBACK", &v(json!("{count} new"))).unwrap().contains("count"));
        assert!(validate("MEETING_SOON", &version(&json!({"title": "{event}"}))).unwrap().contains("MEETING_SOON"));
    }

    #[test]
    fn messages_match_django() {
        let s = "STREAK_RESCUE";
        assert_eq!(
            validate(s, &version(&json!({"title": "{"}))).unwrap(),
            "STREAK_RESCUE.a title has a stray { or }. Write {{ or }} for a literal brace."
        );
        assert_eq!(
            validate(s, &version(&json!({"title": "{days!r}"}))).unwrap(),
            "STREAK_RESCUE.a title: write {days} with nothing after the name."
        );
        assert_eq!(
            validate(s, &version(&json!({"zz": 1, "aa": 2}))).unwrap(),
            "STREAK_RESCUE.a has an unknown field: aa."
        );
        assert_eq!(
            validate(s, &version(&json!({"title": "{}"}))).unwrap().split(',').next().unwrap(),
            "STREAK_RESCUE.a title uses {}"
        );
    }
}
