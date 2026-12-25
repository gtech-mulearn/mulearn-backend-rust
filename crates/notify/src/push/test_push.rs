//! `POST push/admin/test/`: Django's `AdminTestAPI`. A team member sends a
//! push to their own devices, to check copy and links; it goes out at once
//! through [`super::sender`]. Every try is logged (`PUSH_TEST_SEND`, with
//! its outcome).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message as Text, ok_with};
use platform::form::Body;
use platform::py;
use serde_json::{Map, Value, json};

use super::campaigns::route_ok;
use super::campaigns::step::NOT_CONFIGURED;
use super::sender::{self, Message, Outcome};
use crate::NotifyState;
use crate::team::audit::{Spec, record};
use crate::team::require;

/// The title when none is sent.
pub const TITLE: &str = "Test push";
/// The body when none is sent.
pub const BODY: &str = "Push notifications work on this device.";
/// A route that is not an app path.
pub const BAD_ROUTE: &str = "Link must be an app path like /events or /tasks.";

/// `(request.data.get(key) or default).strip()[:limit]`. A value that is
/// not text is refused (Django answered 500, W2-NTF-10).
///
/// ```
/// use notify::push::test_push::field;
/// use serde_json::json;
/// assert_eq!(field(None, "title", "dflt", 4), Ok("dflt".into()));
/// assert_eq!(field(Some(&json!("  abcdef ")), "title", "dflt", 4), Ok("abcd".into()));
/// assert_eq!(field(Some(&json!("   ")), "title", "dflt", 4), Ok(String::new()));
/// assert_eq!(field(Some(&json!(0)), "title", "dflt", 4), Ok("dflt".into()));
/// assert_eq!(field(Some(&json!(5)), "title", "dflt", 4), Err("title must be text.".into()));
/// ```
///
/// # Errors
/// A truthy value that is not text.
pub fn field(value: Option<&Value>, key: &str, default: &str, limit: usize) -> Result<String, String> {
    match value {
        Some(Value::String(s)) if !s.is_empty() => Ok(py::prefix(py::strip(s), limit).to_owned()),
        Some(v) if py::truthy(v) && !v.is_string() => Err(format!("{key} must be text.")),
        _ => Ok(py::prefix(py::strip(default), limit).to_owned()),
    }
}

/// The message in `body`, checked as Django checks it.
///
/// # Errors
/// A value that is not text, or a route that is not an app path.
pub fn message(body: &Body) -> Result<Message, String> {
    let title = field(body.get("title"), "title", TITLE, 100)?;
    let text = field(body.get("body"), "body", BODY, 240)?;
    let route = Some(field(body.get("route"), "route", "", usize::MAX)?).filter(|r| !r.is_empty());
    if !route_ok(route.as_deref()) {
        return Err(BAD_ROUTE.to_owned());
    }
    Ok(Message { title, body: text, route })
}

/// The test's audit entry, with `outcome`.
async fn log(st: &NotifyState, user: &AuthUser, m: &Message, outcome: Value) -> ApiResult<()> {
    let roles = st.core.permissions.roles(user.id()).await?;
    let mut new_data = Map::new();
    new_data.insert("title".into(), json!(m.title));
    new_data.insert("body".into(), json!(m.body));
    new_data.insert("route".into(), json!(m.route));
    new_data.insert("outcome".into(), outcome);
    let spec = Spec {
        action: Action::PushTestSend,
        actor_id: user.id(),
        roles: &roles,
        new_data: Some(new_data),
        old_data: None,
        audience_size: None,
        audience_label: None,
        title: Some(&m.title),
    };
    let mut conn = st.core.pool.acquire().await?;
    record(&mut conn, spec, "push_test", user.id()).await?;
    Ok(())
}

/// The answer to a delivery: sent to a device, or why not (Django shows the
/// outcome as a Python dict).
///
/// ```
/// use notify::push::sender::Outcome;
/// let none = notify::push::test_push::answer(&Outcome { skipped: Some("no_device"), ..Outcome::default() });
/// assert_eq!(none.unwrap_err(), "No push was sent: register this account on a phone first \
///     ({'sent': 0, 'failed': 0, 'skipped': {'no_device': 1}, 'deferred': 0, 'retry_after': 0}).");
/// assert!(notify::push::test_push::answer(&Outcome { sent: 1, ..Outcome::default() }).is_ok());
/// ```
///
/// # Errors
/// Nothing was sent.
pub fn answer(outcome: &Outcome) -> Result<Value, String> {
    let shown = outcome.to_json();
    if outcome.sent > 0 {
        return Ok(shown);
    }
    Err(format!("No push was sent: register this account on a phone first ({}).", py::repr(&shown)))
}

/// `POST push/admin/test/`.
///
/// # Errors
/// No access, a bad field, push not configured, nothing sent, or the
/// database fails.
pub async fn send(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let m = message(&body).map_err(ApiError::bad)?;
    if !st.core.settings.push_configured {
        log(&st, &user, &m, json!({"error": "not configured"})).await?;
        return Err(ApiError::bad(NOT_CONFIGURED));
    }
    let now = platform::time::now_micros();
    let key = format!("TEST:{}", now.format("%Y%m%d%H%M%S"));
    let outcome = sender::deliver(&st, user.id(), &m, &key, now).await?;
    log(&st, &user, &m, outcome.to_json()).await?;
    let shown = answer(&outcome).map_err(ApiError::bad)?;
    Ok(ok_with(&Text::general("Test push sent to your devices."), &shown))
}
