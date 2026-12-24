//! The IG-lead task form (`_BaseIGTaskWriteSerializer`,
//! ig/task_serializers.py) and the body rules of its views.
//!
//! - The body is read as Django's `_normalize_task_payload` reads it: a form
//!   body becomes an object of last values (JSON rules then apply), and
//!   `skill_ids` is taken aside (a list, or text holding a JSON list).
//! - Admin-only and server-managed fields are refused by name.
//! - Fields, in the serializer's order: `hashtag` (stripped, unique),
//!   `discord_link` (`http(s)`, W2-TSK-26), `title`, `description`, `karma`
//!   (1 or more), `channel`, `type`, `level`, `ig` (active), `skill_ids`
//!   (active skills). A create or `PUT` needs `hashtag`, `title`, `karma`,
//!   `type` and `ig`; a `PATCH` is partial.

use platform::envelope::ApiError;
use platform::form::{Body, CharSpec, Errors, INVALID_URL, NULL, char_field, list_items};
use platform::py;
use serde_json::{Map, Value};
use sqlx::MySqlConnection;

use crate::changes::{Changes, Val};
use crate::fields::{int, key, text};
use crate::row::TaskRow;
use crate::rules::{self, KARMA_MIN};
use crate::skills;

/// Django's `LOCKED_IG_TASK_FIELDS`, sorted.
pub const LOCKED: [&str; 32] = [
    "active",
    "approval_status",
    "bonus_karma",
    "bonus_time",
    "created_at",
    "created_by",
    "created_by_id",
    "deleted_at",
    "deleted_by",
    "deleted_by_id",
    "event",
    "event_fk",
    "event_fk_id",
    "event_id",
    "id",
    "is_deleted",
    "org",
    "org_id",
    "rejection_reason",
    "requested_at",
    "requested_by",
    "requested_by_id",
    "reviewed_at",
    "reviewed_by_admin",
    "reviewed_by_admin_id",
    "submitted_by_company",
    "submitted_by_company_id",
    "updated_at",
    "updated_by",
    "updated_by_id",
    "usage_count",
    "variable_karma",
];

/// Django's text for a locked field.
pub const LOCKED_TEXT: &str = "This field cannot be set by IG Leads.";
/// `validate_ig`'s text.
pub const IG_INACTIVE: &str = "Selected Interest Group is not active.";

const HASHTAG: CharSpec = CharSpec::text(75);
const LINK: CharSpec = CharSpec::optional(200);
const TITLE: CharSpec = CharSpec::text(75);
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
const SKILL_ID: CharSpec = CharSpec { max_length: Some(36), allow_null: false, allow_blank: false, trim: true };

/// A body as the IG views read it.
#[derive(Debug)]
pub struct Payload {
    /// The fields, with JSON rules.
    pub body: Body,
    /// `skill_ids` as given, if given.
    pub skill_ids: Option<Value>,
}

/// Django's `_normalize_task_payload`.
pub fn normalize(body: &Body) -> Result<Payload, ApiError> {
    if body.non_object.is_some() {
        return Err(ApiError::bad("Request body must be a JSON object."));
    }
    let mut data = Map::new();
    for k in body.keys() {
        let value = match (k, body.list(k)) {
            ("skill_ids", Some(Ok(values))) if body.is_form() => match values.as_slice() {
                [Value::String(one)] if one.trim_start().starts_with('[') => Value::String(one.clone()),
                _ => Value::Array(values),
            },
            _ => body.get(k).cloned().unwrap_or(Value::Null),
        };
        data.insert(k.to_owned(), value);
    }
    let skill_ids = data.remove("skill_ids").map(|v| match v {
        Value::String(text) => serde_json::from_str(&text).unwrap_or(Value::String(text)),
        other => other,
    });
    Ok(Payload { body: Body::from_json(data), skill_ids })
}

/// Django's `_reject_locked_fields`: one error per locked field given.
pub fn locked(payload: &Payload) -> Option<ApiError> {
    let mut errors = Errors::default();
    for field in LOCKED.iter().filter(|f| payload.body.get(f).is_some()) {
        errors.add(field, LOCKED_TEXT);
    }
    (!errors.is_empty()).then(|| errors.into_message_error())
}

/// The interest group named in the body, before validation (Django checks
/// the caller leads it first).
pub fn target_ig(payload: &Payload) -> Option<&str> {
    payload.body.get("ig").and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// A valid body.
#[derive(Debug, Default)]
pub struct Checked {
    /// The columns to write.
    pub changes: Changes,
    /// The skills to link, when `skill_ids` was given.
    pub skill_ids: Option<Vec<String>>,
    /// The code of the interest group given, if one was.
    pub ig_code: Option<String>,
}

/// `skill_ids`: a list of ids, each active (`validate_skill_ids`).
async fn skill_ids(
    conn: &mut MySqlConnection,
    given: &Value,
    errors: &mut Errors,
) -> sqlx::Result<Option<Vec<String>>> {
    let items = match given {
        Value::Array(items) => items,
        Value::Null => {
            errors.add("skill_ids", NULL);
            return Ok(None);
        }
        other => {
            errors.add("skill_ids", format!("Expected a list of items but got type \"{}\".", py::type_name(other)));
            return Ok(None);
        }
    };
    let ids = match list_items(items, |v| char_field(v, &SKILL_ID)) {
        Ok(ids) => ids.into_iter().flatten().collect::<Vec<_>>(),
        Err(per_item) => {
            errors.set("skill_ids", per_item);
            return Ok(None);
        }
    };
    if let Some(message) = skills::too_many(&ids) {
        errors.add("skill_ids", message);
        return Ok(None);
    }
    match skills::active_or_unknown(conn, &ids).await? {
        Ok(active) => Ok(Some(active)),
        Err(unknown) => {
            errors.add("skill_ids", format!("Invalid or inactive skill IDs: {}", unknown.join(", ")));
            Ok(None)
        }
    }
}

/// `ig`: required, and active (`validate_ig`); its code is kept.
async fn ig(
    conn: &mut MySqlConnection,
    body: &Body,
    full: bool,
    out: &mut Checked,
    errors: &mut Errors,
) -> sqlx::Result<()> {
    key(conn, body, "ig", "ig_id", true, full, &mut out.changes, errors).await?;
    let Some(Val::Text(Some(id))) = out.changes.get("ig_id").cloned() else { return Ok(()) };
    let (status, code): (String, String) =
        sqlx::query_as("SELECT status, code FROM interest_group WHERE id = ?").bind(&id).fetch_one(&mut *conn).await?;
    if status == "active" {
        out.ig_code = Some(code);
    } else {
        out.changes.set.retain(|(c, _)| *c != "ig_id");
        errors.add("ig", IG_INACTIVE);
    }
    Ok(())
}

/// Validates `payload`; `editing` is the task a `PUT` or `PATCH` changes,
/// `partial` a `PATCH`.
pub async fn validate(
    conn: &mut MySqlConnection,
    payload: &Payload,
    editing: Option<&TaskRow>,
    partial: bool,
) -> sqlx::Result<Result<Checked, Errors>> {
    let (body, full) = (&payload.body, !partial);
    let mut out = Checked::default();
    let mut errors = Errors::default();
    if let Some(hashtag) = text(body, "hashtag", &HASHTAG, full, &mut errors) {
        let hashtag = hashtag.unwrap_or_default();
        match rules::hashtag_clash(conn, &hashtag, editing.map(|t| t.id.as_str())).await? {
            Some(message) => errors.add("hashtag", message),
            None => out.changes.put("hashtag", Val::Text(Some(hashtag))),
        }
    }
    if let Some(link) = text(body, "discord_link", &LINK, false, &mut errors) {
        if link.as_deref().is_some_and(|l| !l.is_empty() && !rules::link_ok(l)) {
            errors.add("discord_link", INVALID_URL);
        } else {
            out.changes.put("discord_link", Val::Text(link));
        }
    }
    if let Some(title) = text(body, "title", &TITLE, full, &mut errors) {
        out.changes.put("title", Val::Text(title));
    }
    if let Some(description) = text(body, "description", &DESCRIPTION, false, &mut errors) {
        out.changes.put("description", Val::Text(description));
    }
    int(body, "karma", "karma", (false, KARMA_MIN), full, &mut out.changes, &mut errors);
    key(conn, body, "channel", "channel_id", false, full, &mut out.changes, &mut errors).await?;
    key(conn, body, "type", "type_id", true, full, &mut out.changes, &mut errors).await?;
    key(conn, body, "level", "level_id", false, full, &mut out.changes, &mut errors).await?;
    ig(conn, body, full, &mut out, &mut errors).await?;
    if let Some(given) = &payload.skill_ids {
        out.skill_ids = skill_ids(conn, given, &mut errors).await?;
    }
    Ok(if errors.is_empty() { Ok(out) } else { Err(errors) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue, header};
    use serde_json::json;

    fn parse(ct: &'static str, text: &str) -> Body {
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
        Body::parse(&h, text.as_bytes()).unwrap_or_default()
    }

    #[test]
    fn locked_fields_are_sorted_and_unique() {
        let mut sorted = LOCKED.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, LOCKED);
    }

    #[test]
    fn a_form_body_reads_as_django_normalizes_it() {
        let p = normalize(&parse("application/x-www-form-urlencoded", "title=a&title=b&skill_ids=1&skill_ids=2"))
            .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(p.body.get("title"), Some(&json!("b")));
        assert!(!p.body.is_form());
        assert_eq!(p.body.get("skill_ids"), None);
        assert_eq!(p.skill_ids, Some(json!(["1", "2"])));
        let p = normalize(&parse("application/x-www-form-urlencoded", "skill_ids=%20%5B%22x%22%5D"))
            .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(p.skill_ids, Some(json!(["x"])));
        let p = normalize(&parse("application/json", "{\"skill_ids\": \"a,b\"}")).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(p.skill_ids, Some(json!("a,b")));
        assert!(normalize(&parse("application/json", "[1]")).is_err());
    }

    #[test]
    fn locked_fields_are_refused_by_name() {
        let p = normalize(&parse("application/json", "{\"usage_count\": 1, \"active\": true, \"title\": \"x\"}"))
            .unwrap_or_else(|e| panic!("{e:?}"));
        let Some(ApiError::BadRequest { message, .. }) = locked(&p) else { panic!("400 expected") };
        let keys: Vec<&str> = message.extra.keys().map(String::as_str).collect();
        assert_eq!(keys, ["active", "usage_count"]);
        let ok = normalize(&parse("application/json", "{\"title\": \"x\", \"ig\": \"g\"}"))
            .unwrap_or_else(|e| panic!("{e:?}"));
        assert!(locked(&ok).is_none());
        assert_eq!(target_ig(&ok), Some("g"));
    }
}
