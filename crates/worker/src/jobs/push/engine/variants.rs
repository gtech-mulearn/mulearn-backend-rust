//! Copy versions (Django's `api/push/engine.py`: `_clock`, `_fmt`,
//! `pick_variant`, `render_variant`, `recent_variant_keys`,
//! `apply_variants`, `_first_message`; and `api/push/config.py`:
//! `rule_variants`).
//!
//! A version is filled like Python's `str.format(**values)`: `{name}` takes
//! the value, `{{`/`}}` are literal braces, and a template that cannot be
//! filled (a stray brace, an unknown or positional field, a conversion or a
//! format spec) is sent as written.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, TimeZone, Utc};
use notify::push::config::defaults::{LEGACY_COPY_KEYS, RULES};
use notify::push::config::variants::fields;
use platform::py;
use platform::sql::query_as_in;
use serde_json::{Map, Value, json};

use super::select::{Candidate, Values};
use crate::jobs::push::deliver::Message;

/// How far back rotation looks for the versions a person already got
/// (`ROTATION_LOOKBACK_DAYS`): longer than the fatigue lookback, so a weekly
/// nudge cycles through its versions.
pub const ROTATION_LOOKBACK_DAYS: i64 = 35;

/// The versions each user got per rule, newest first:
/// `(user_id, rule) -> [key, ...]`.
pub type Recent = BTreeMap<(String, String), Vec<String>>;

/// `_clock`: `6:00 PM` (no leading zero).
pub fn clock<Tz: TimeZone>(local: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    local.format("%I:%M %p").to_string().trim_start_matches('0').to_owned()
}

/// `_fmt`: `template` filled with `values`, or as written when it cannot
/// be filled.
pub fn fmt(template: &str, values: &Values) -> String {
    let Some(found) = fields(template) else { return template.to_owned() };
    if found.iter().any(|f| f.decorated || !values.contains_key(f.name.as_str())) {
        return template.to_owned();
    }
    // Every field is now a plain `{name}` (or `{name:}`) with a value.
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let name: String = chars.by_ref().take_while(|c| *c != '}').collect();
                let name = name.strip_suffix(':').unwrap_or(&name);
                out.push_str(&values.get(name).map(py::to_str).unwrap_or_default());
            }
            other => out.push(other),
        }
    }
    out
}

/// The version field each old single-copy key fills (`_LEGACY_FIELDS`,
/// `_LEGACY_FIELDS_COMEBACK`).
fn legacy_fields(rule: &str) -> [(&'static str, Option<&'static str>); 3] {
    if rule == "COMEBACK" {
        [("title", Some("title")), ("body", Some("body_with_tasks")), ("body_no_tasks", Some("body_default"))]
    } else {
        [("title", Some("title")), ("body", Some("body")), ("body_no_tasks", None)]
    }
}

/// `rule_variants`: the versions to rotate for `rule`. A row that still has
/// old single-copy keys becomes one `legacy` version, each field falling
/// back to the first default version's.
pub fn rule_variants(rule: &str, cfg: &Value) -> Vec<Value> {
    if LEGACY_COPY_KEYS.iter().any(|k| cfg.get(k).is_some()) {
        let first = &RULES[rule]["variants"][0];
        let mut legacy = Map::new();
        legacy.insert("key".into(), json!("legacy"));
        for (name, old) in legacy_fields(rule) {
            let value = old.and_then(|o| cfg.get(o)).filter(|v| v.as_str().is_some_and(|s| !py::strip(s).is_empty()));
            legacy.insert(name.into(), value.unwrap_or(&first[name]).clone());
        }
        return vec![Value::Object(legacy)];
    }
    cfg["variants"].as_array().cloned().unwrap_or_default()
}

/// `pick_variant`: a version the person has not had in their last
/// `len - 1` nudges of this rule (`recent`: keys, newest first), chosen by
/// `pick(n)` (an index below `n`); `None` when there are none.
pub fn pick_variant<'a>(
    variants: &'a [Value],
    recent: &[String],
    pick: &mut impl FnMut(usize) -> usize,
) -> Option<&'a Value> {
    if variants.len() <= 1 {
        return variants.first();
    }
    let blocked = &recent[..recent.len().min((variants.len() - 1).max(1))];
    let open: Vec<&Value> =
        variants.iter().filter(|v| !v["key"].as_str().is_some_and(|k| blocked.iter().any(|b| b == k))).collect();
    let choices: Vec<&Value> = if open.is_empty() { variants.iter().collect() } else { open };
    Some(choices[pick(choices.len()) % choices.len()])
}

/// `render_variant`: `(title, body)` filled with `values`. COMEBACK uses
/// `body_no_tasks` when there are no new tasks. Never fails.
pub fn render_variant(rule: &str, variant: &Value, values: &Values) -> (String, String) {
    let text = |name: &str| variant[name].as_str().filter(|s| !s.is_empty());
    let mut body = text("body").unwrap_or("");
    if rule == "COMEBACK" && !values.get("count").is_some_and(py::truthy) {
        body = text("body_no_tasks").unwrap_or(body);
    }
    (fmt(text("title").unwrap_or(""), values), fmt(body, values))
}

/// `_first_message`: the default version's text, on `route`; `None` when the
/// rule has no versions. [`apply_variants`] replaces it for the send.
pub fn first_message(rule: &str, cfg: &Value, values: &Values, route: String) -> Option<Message> {
    let variants = rule_variants(rule, cfg);
    let (title, body) = render_variant(rule, variants.first()?, values);
    Some(Message { title, body, route: Some(route), data: Map::new(), variant: None })
}

/// `apply_variants`: gives each chosen candidate a rotated copy version, in
/// place; the version string is `<RULE>:<key>`.
pub fn apply_variants(
    chosen: &mut BTreeMap<String, Candidate>,
    config: &Value,
    recent: &Recent,
    pick: &mut impl FnMut(usize) -> usize,
) {
    for (user, c) in chosen.iter_mut() {
        let variants = rule_variants(c.rule, &config["rules"][c.rule]);
        let seen = recent.get(&(user.clone(), c.rule.to_owned())).map_or(&[][..], Vec::as_slice);
        let Some(v) = pick_variant(&variants, seen, pick) else { continue };
        (c.message.title, c.message.body) = render_variant(c.rule, v, &c.values);
        c.message.variant = Some(format!("{}:{}", c.rule, py::to_str(&v["key"])));
    }
}

/// `recent_variant_keys`: the versions each of `users` got in sent
/// engagement nudges since `lookback_days` before `now`, in one query.
///
/// # Errors
/// The query fails.
pub async fn recent_variant_keys(
    conn: &mut sqlx::MySqlConnection,
    users: &[String],
    now: DateTime<Utc>,
    lookback_days: i64,
) -> sqlx::Result<Recent> {
    let mut out = Recent::new();
    if users.is_empty() {
        return Ok(out);
    }
    let since = (now - Duration::days(lookback_days)).naive_utc();
    let rows: Vec<(String, String)> = query_as_in(
        "SELECT user_id, variant FROM push_delivery_log WHERE source = 'engagement' AND status = 'sent' \
         AND variant IS NOT NULL AND created_at >= ? AND user_id IN ({ids}) ORDER BY user_id, created_at DESC",
        &[platform::sql::Arg::Time(since)],
        users,
    )
    .fetch_all(conn)
    .await?;
    for (user, variant) in rows {
        if let Some((rule, key)) = variant.split_once(':').filter(|(r, k)| !r.is_empty() && !k.is_empty()) {
            out.entry((user, rule.to_owned())).or_default().push(key.to_owned());
        }
    }
    Ok(out)
}

/// A random index below `n` (at least 1), from a fresh v4 UUID's random
/// bits: the engine's `random.Random().choice`.
pub fn random_index(n: usize) -> usize {
    (uuid::Uuid::new_v4().as_u128() % n.max(1) as u128) as usize
}

#[cfg(test)]
#[path = "variants_tests.rs"]
mod tests;
