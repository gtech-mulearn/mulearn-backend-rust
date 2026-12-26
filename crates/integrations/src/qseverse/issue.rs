//! `POST qseverse/issue-vc/` (`IssueVerifiableCredentialView`): issues a
//! credential in μLearn's name through QSeverse, which mails it.
//!
//! The request and response shapes are Django's, but the credential is
//! built on the server (W5-QSV-1, -5): the caller must be logged in and
//! hold an achievement with `has_vc` whose `template_id` is the one asked
//! for; its name and description name the credential (an empty description
//! is sent as `""`); `full_name` and `email` are the caller's own; `type` is
//! Badge, Certificate or Recognition; `did` must be one of the caller's
//! connected DIDs (one search call). A client's `full_name`, `email`,
//! `phone` and `credential_info` values are accepted and not used.
//! Validation errors are in `response`, as on Django.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::form::{Body, CharSpec, Errors, NULL, REQUIRED, UNKNOWN, char_field};
use platform::{ApiError, ApiResult, envelope};
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use super::reads::{holder, own_dids};
use super::{Qseverse, as_response};
use crate::IntegrationsState;

/// The credential types QSeverse issues.
pub const TYPES: [&str; 3] = ["Badge", "Certificate", "Recognition"];
/// `template_id` names no `has_vc` achievement the caller holds.
pub const NOT_HELD: &str = "You do not hold an achievement that issues this credential.";
/// `did` is not one of the caller's connected DIDs.
pub const NOT_CONNECTED: &str = "This DID is not connected to your account.";

/// A DRF `CharField()`: required, trimmed, not blank, no length limit.
const TEXT: CharSpec = CharSpec { max_length: None, ..CharSpec::text(0) };

/// What the caller asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// `subject_info.type`.
    pub kind: String,
    /// `subject_info.did`.
    pub did: String,
    /// `template_id`.
    pub template_id: String,
    /// `credential_info.name`: which achievement to prefer when several
    /// held ones share the template.
    pub name: Option<String>,
}

/// The errors of a nested object (`DRF`'s nested serializer): `None` when
/// it is an object whose keys are all in `allowed`.
fn nested(value: &Value, allowed: &[&str]) -> Option<Value> {
    let Some(map) = value.as_object() else {
        if value.is_null() {
            return Some(json!([NULL]));
        }
        let text = format!("Invalid data. Expected a dictionary, but got {}.", platform::py::type_name(value));
        return Some(json!({"non_field_errors": [text]}));
    };
    let unknown: Map<String, Value> =
        map.keys().filter(|k| !allowed.contains(&k.as_str())).map(|k| (k.clone(), json!([UNKNOWN]))).collect();
    (!unknown.is_empty()).then_some(Value::Object(unknown))
}

/// One required text field of a nested object; its error goes in `errors`.
fn text(map: &Map<String, Value>, key: &str, errors: &mut Map<String, Value>) -> Option<String> {
    match map.get(key).map_or_else(|| Err(REQUIRED.to_owned()), |v| char_field(v, &TEXT)) {
        Ok(v) => v,
        Err(e) => {
            errors.insert(key.to_owned(), json!([e]));
            None
        }
    }
}

/// The body as an [`Ask`], or DRF's errors (for the envelope's `response`).
///
/// ```
/// use integrations::qseverse::issue::ask;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// let a = ask(&body(json!({"subject_info": {"type": "Badge", "did": "d", "phone": "1"}, "template_id": "t"}))).unwrap();
/// assert_eq!((a.kind.as_str(), a.did.as_str(), a.template_id.as_str(), a.name), ("Badge", "d", "t", None));
/// assert_eq!(ask(&body(json!({"subject_info": {"type": "Medal", "did": "d"}, "template_id": "t"}))).unwrap_err(),
///            json!({"subject_info": {"type": ["\"Medal\" is not a valid choice."]}}));
/// assert_eq!(ask(&body(json!({"x": 1}))).unwrap_err(), json!({"x": ["Unknown field."]}));
/// ```
///
/// # Errors
/// The field errors.
pub fn ask(body: &Body) -> Result<Ask, Value> {
    if let Some(e) =
        body.shape_errors().or_else(|| body.unknown_fields(&["subject_info", "credential_info", "template_id"]))
    {
        return Err(Value::Object(e.0));
    }
    let mut errors = Errors::default();
    let (mut kind, mut did, mut name) = (None, None, None);
    let subject = body.get("subject_info");
    match subject.map(|v| (v, nested(v, &["type", "did", "full_name", "email", "phone"]))) {
        None => errors.add("subject_info", REQUIRED),
        Some((_, Some(e))) => errors.set("subject_info", e),
        Some((v, None)) => {
            let (map, mut inner) = (v.as_object().cloned().unwrap_or_default(), Map::new());
            kind = text(&map, "type", &mut inner);
            if let Some(k) = kind.as_deref().filter(|k| !TYPES.contains(k)) {
                inner.insert("type".into(), json!([format!("\"{k}\" is not a valid choice.")]));
                kind = None;
            }
            did = text(&map, "did", &mut inner);
            if !inner.is_empty() {
                errors.set("subject_info", Value::Object(inner));
            }
        }
    }
    if let Some(v) = body.get("credential_info") {
        match nested(v, &["name", "description"]) {
            Some(e) => errors.set("credential_info", e),
            None => name = v.get("name").and_then(Value::as_str).map(str::to_owned),
        }
    }
    let template_id = body.char("template_id", &TEXT, true).unwrap_or_else(|e| {
        errors.add("template_id", e);
        None
    });
    match (kind, did, template_id) {
        (Some(kind), Some(did), Some(template_id)) if errors.is_empty() => Ok(Ask { kind, did, template_id, name }),
        _ => Err(Value::Object(errors.0)),
    }
}

/// The name and description of the `has_vc` achievement with exactly
/// `template_id` that `user_id` holds: the one named `name` if any, else
/// the first held.
///
/// # Errors
/// The query fails.
pub async fn held(
    pool: &MySqlPool,
    user_id: &str,
    template_id: &str,
    name: Option<&str>,
) -> sqlx::Result<Option<(String, String)>> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT a.name, a.description, a.template_id FROM user_achievements_log l
         JOIN achievement a ON a.id = l.achievement_id
         WHERE l.user_id = ? AND a.has_vc = 1 AND a.template_id = ? ORDER BY l.created_at, l.id",
    )
    .bind(user_id)
    .bind(template_id)
    .fetch_all(pool)
    .await?;
    let exact: Vec<(String, String)> =
        rows.into_iter().filter(|(_, _, t)| t == template_id).map(|(n, d, _)| (n, d)).collect();
    let preferred = exact.iter().position(|(n, _)| Some(n.as_str()) == name).unwrap_or(0);
    Ok(exact.into_iter().nth(preferred))
}

/// `POST issue-vc/`.
pub async fn issue(
    State(st): State<IntegrationsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let ask = ask(&body).map_err(ApiError::bad_response)?;
    let pool = &st.core.pool;
    let me = holder(pool, user.id()).await?;
    let Some((name, description)) = held(pool, user.id(), &ask.template_id, ask.name.as_deref()).await? else {
        return Err(ApiError::bad_response(json!({"template_id": [NOT_HELD]})));
    };
    let qs = Qseverse::of(&st.core)?;
    if !own_dids(&qs, &me.muid).await?.iter().any(|d| d.as_str() == Some(ask.did.as_str())) {
        return Err(ApiError::bad_response(json!({"subject_info": {"did": [NOT_CONNECTED]}})));
    }
    let payload = json!({
        "api_key": qs.key(),
        "subject_info": {"type": ask.kind, "did": ask.did, "full_name": me.full_name, "email": me.email},
        "credential_info": {"name": name, "description": description},
        "template_id": ask.template_id,
        "send_email": true,
    });
    let answer = qs.post("api/issue_vc_app", &payload).await?;
    Ok(envelope::ok(&as_response(answer)))
}
