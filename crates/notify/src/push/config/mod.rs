//! `GET` and `PATCH push/admin/config/`: the push engine's settings.
//!
//! Reading needs the team's access; changing them needs a verified Admin
//! (`push_config.write`). A change is checked whole before anything is
//! written (Django rolled back on the first bad section), then each
//! changed section is saved under a row lock (W2-NTF-12) and logged. The
//! hours a `global` change leaves are checked against the locked row
//! ([`hours`]).

pub mod defaults;
pub mod hours;
pub mod store;
pub mod variants;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::form::Body;
use platform::permission::Permission;
use platform::{py, time};
use serde_json::{Map, Value};

use self::defaults::{GLOBAL_LIMITS, LEGACY_COPY_KEYS, PUSH_TYPES, RULES, legacy_copy_keys};
use crate::NotifyState;
use crate::team::audit::{Spec, record};
use crate::team::require;

/// One section to save: its row key, the keys to set, and whether the old
/// single-copy keys go (a rule saved with versions).
#[derive(Debug, PartialEq)]
pub struct Section {
    /// `global`, `rule:<KEY>` or `types`.
    pub key: String,
    /// The keys to set over the stored row.
    pub patch: Map<String, Value>,
    /// Drop [`LEGACY_COPY_KEYS`] from the row.
    pub drop_legacy: bool,
}

/// `GET push/admin/config/`.
///
/// # Errors
/// No access, or the database fails.
pub async fn get_config(State(st): State<NotifyState>, user: AuthUser) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    answer(&st).await
}

async fn answer(st: &NotifyState) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let rows = store::load(&mut conn, &[], false).await?;
    Ok(ok(&store::answer(&rows, st.core.settings.push_configured)))
}

/// `PATCH push/admin/config/`: saves the sections the body names and
/// answers as `GET`.
///
/// # Errors
/// Not a verified Admin, a bad value (400 with Django's message), or the
/// database fails.
pub async fn patch_config(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::PushConfigWrite).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let sections = match plan(|k| body.get(k)) {
        Ok(sections) => sections,
        Err(message) => return Err(ApiError::bad(hours_first(&st, &body).await?.unwrap_or(message))),
    };
    let roles = st.core.permissions.roles(user.id()).await?;
    let keys: Vec<&str> = sections.iter().map(|s| s.key.as_str()).collect();
    let mut tx = st.core.pool.begin().await?;
    let committed = store::load(&mut tx, &keys, false).await?;
    store::ensure(&mut tx, &keys, user.id()).await?;
    let stored = store::load(&mut tx, &keys, true).await?;
    if let Some(global) = sections.iter().find(|s| s.key == "global") {
        // Nothing is kept on a refusal: the transaction rolls back.
        hours::check(&store::global(&stored), &global.patch).map_err(ApiError::bad)?;
    }
    let (mut old, mut new) = (Map::new(), Map::new());
    for s in &sections {
        let before = stored.get(&s.key).cloned().unwrap_or_else(|| Value::Object(Map::new()));
        let mut merged = before.as_object().cloned().unwrap_or_default();
        merged.extend(s.patch.clone());
        if s.drop_legacy {
            merged.retain(|k, _| !LEGACY_COPY_KEYS.contains(&k.as_str()));
        }
        let merged = Value::Object(merged);
        if merged == before {
            // A section that had no row and stays empty keeps none.
            if !committed.contains_key(&s.key) && before.as_object().is_some_and(Map::is_empty) {
                store::forget(&mut tx, &s.key).await?;
            }
            continue;
        }
        store::save(&mut tx, &s.key, &merged, user.id()).await?;
        old.insert(s.key.clone(), before);
        new.insert(s.key.clone(), merged);
    }
    let changed = !new.is_empty();
    if changed {
        let spec = Spec {
            action: Action::PushConfigUpdate,
            actor_id: user.id(),
            roles: &roles,
            new_data: Some(new),
            old_data: Some(Value::Object(old)),
            audience_size: None,
            audience_label: None,
            title: None,
        };
        record(&mut tx, spec, "push_config", "config").await?;
    }
    tx.commit().await?;
    if changed {
        st.core.django_cache.delete(&[store::CACHE_KEY]).await;
    }
    answer(&st).await
}

/// The hours' refusal of a body whose later section is bad too: Django
/// checks the hours as soon as `global` passes, before `rules` and `types`,
/// so their message is the answer. `None` when `global` is missing or bad
/// itself, or its hours pass.
///
/// # Errors
/// The database fails.
async fn hours_first(st: &NotifyState, body: &Body) -> ApiResult<Option<String>> {
    let Ok(sections) = plan(|k| if k == "global" { body.get(k) } else { None }) else { return Ok(None) };
    let Some(global) = sections.first().filter(|g| hours::touched(&g.patch)) else { return Ok(None) };
    let mut conn = st.core.pool.acquire().await?;
    let rows = store::load(&mut conn, &["global"], false).await?;
    Ok(hours::check(&store::global(&rows), &global.patch).err().map(str::to_owned))
}

/// Django's checks of a settings change, in its order (`_apply_patch`):
/// the sections to save, or the first error's message. `get` reads the
/// body's top-level keys.
///
/// A whole number must not be a JSON `true` (W2-NTF-11), a zone must be
/// text (W2-NTF-10), and `types` names only push-eligible types (W2-NTF-12).
///
/// # Errors
/// The message of the first bad value.
pub fn plan<'a>(get: impl Fn(&str) -> Option<&'a Value>) -> Result<Vec<Section>, String> {
    let mut out = Vec::new();
    if let Some(g) = get("global") {
        let Value::Object(g) = g else { return Err("global must be an object.".into()) };
        let mut clean = Map::new();
        for (k, v) in g {
            check_global(k, v)?;
            clean.insert(k.clone(), v.clone());
        }
        out.push(Section { key: "global".into(), patch: clean, drop_legacy: false });
    }
    if let Some(r) = get("rules") {
        let Value::Object(r) = r else { return Err("rules must be an object.".into()) };
        for (key, patch) in r {
            let (Some(default), Value::Object(patch)) = (RULES.get(key), patch) else {
                return Err(format!("Unknown rule: {key}."));
            };
            for (k, v) in patch {
                check_rule_value(key, default, k, v)?;
            }
            out.push(Section {
                key: format!("rule:{key}"),
                patch: patch.clone(),
                drop_legacy: patch.contains_key("variants"),
            });
        }
    }
    if let Some(t) = get("types") {
        let bad = || "types must map notification types to true or false.".to_owned();
        let Value::Object(t) = t else { return Err(bad()) };
        if !t.values().all(Value::is_boolean) {
            return Err(bad());
        }
        if let Some(k) = t.keys().find(|k| !PUSH_TYPES.contains(&k.as_str())) {
            return Err(format!("{k} is not a notification type that can push."));
        }
        out.push(Section { key: "types".into(), patch: t.clone(), drop_legacy: false });
    }
    Ok(out)
}

fn check_global(k: &str, v: &Value) -> Result<(), String> {
    match k {
        "kill_switch" if !v.is_boolean() => Err("kill_switch must be true or false.".into()),
        "kill_switch" => Ok(()),
        "default_timezone" if v.as_str().is_some_and(time::is_zone) => Ok(()),
        "default_timezone" => Err("default_timezone must be an IANA name.".into()),
        _ => {
            let Some(&(_, lo, hi)) = GLOBAL_LIMITS.iter().find(|(name, ..)| *name == k) else {
                return Err(format!("Unknown setting: {k}."));
            };
            match v.as_i64() {
                Some(n) if (lo..=hi).contains(&n) => Ok(()),
                _ => Err(format!("{k} must be a whole number from {lo} to {hi}.")),
            }
        }
    }
}

fn check_rule_value(rule: &str, default: &Value, k: &str, v: &Value) -> Result<(), String> {
    if k == "variants" {
        return variants::validate(rule, v).map_or(Ok(()), Err);
    }
    if legacy_copy_keys(rule).contains(&k) {
        return if v.is_string() { Ok(()) } else { Err(format!("{rule}.{k} must be text.")) };
    }
    match default.get(k) {
        None => Err(format!("Unknown setting for {rule}: {k}.")),
        Some(d) if py::type_name(d) != py::type_name(v) => Err(format!("{rule}.{k} has the wrong type.")),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn run(body: &Value) -> Result<Vec<Section>, String> {
        plan(|k| body.get(k))
    }

    #[test]
    fn sections_come_in_djangos_order_with_djangos_messages() {
        let ok = run(&json!({"types": {"KARMA_AWARDED": false}, "global": {"daily_cap": 3},
                             "rules": {"COMEBACK": {"enabled": false, "variants": RULES["COMEBACK"]["variants"]}}}))
        .unwrap();
        let keys: Vec<&str> = ok.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["global", "rule:COMEBACK", "types"]);
        assert!(ok[1].drop_legacy && !ok[0].drop_legacy);
        for (body, message) in [
            (json!({"global": []}), "global must be an object."),
            (json!({"global": {"kill_switch": 1}}), "kill_switch must be true or false."),
            (json!({"global": {"default_timezone": 5}}), "default_timezone must be an IANA name."),
            (json!({"global": {"default_timezone": "Mars/Base"}}), "default_timezone must be an IANA name."),
            (json!({"global": {"daily_cap": true}}), "daily_cap must be a whole number from 0 to 50."),
            (json!({"global": {"daily_cap": 51}}), "daily_cap must be a whole number from 0 to 50."),
            (json!({"global": {"daily_cap": 5.0}}), "daily_cap must be a whole number from 0 to 50."),
            (json!({"global": {"nope": 1}}), "Unknown setting: nope."),
            (json!({"rules": 1}), "rules must be an object."),
            (json!({"rules": {"NOPE": {}}}), "Unknown rule: NOPE."),
            (json!({"rules": {"COMEBACK": 1}}), "Unknown rule: COMEBACK."),
            (json!({"rules": {"COMEBACK": {"weight": "9"}}}), "COMEBACK.weight has the wrong type."),
            (json!({"rules": {"COMEBACK": {"weight": true}}}), "COMEBACK.weight has the wrong type."),
            (json!({"rules": {"COMEBACK": {"body_default": 1}}}), "COMEBACK.body_default must be text."),
            (json!({"rules": {"EVENT_SOON": {"body_default": "x"}}}), "Unknown setting for EVENT_SOON: body_default."),
            (json!({"types": {"KARMA_AWARDED": 1}}), "types must map notification types to true or false."),
            (json!({"types": {"ADMIN_BROADCAST": true}}), "ADMIN_BROADCAST is not a notification type that can push."),
            (json!({"global": {"nope": 1}, "rules": {"NOPE": {}}}), "Unknown setting: nope."),
        ] {
            assert_eq!(run(&body).unwrap_err(), message, "{body}");
        }
        assert_eq!(run(&json!({"rules": {"EVENT_SOON": {"title": "x", "lead_hours": 2}}})).unwrap().len(), 1);
    }
}
