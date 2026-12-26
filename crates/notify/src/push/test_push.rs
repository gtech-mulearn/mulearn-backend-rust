//! `POST push/admin/test/`: Django's `AdminTestAPI`. A team member sends a
//! push to their own devices, to check copy and links; it goes out at once
//! through [`super::sender`]. Every try is logged (`PUSH_TEST_SEND`, with
//! its outcome). A try that reaches no phone says why ([`reason`]).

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

/// Why a test push reached no phone (`_test_failure`, Django PR #3538): a
/// code clients can branch on, and a sentence to show. The first cause that
/// applies wins; `unknown` covers a push already sent under this second's
/// key.
///
/// ```
/// use notify::push::sender::Outcome;
/// use notify::push::test_push::reason;
/// let (code, text) = reason(&Outcome { retry_after: 17, ..Outcome::default() });
/// assert_eq!((code, text.as_str()), ("throttled", "This minute's sending limit is used up. Try again in 17 seconds."));
/// assert_eq!(reason(&Outcome::default()), ("unknown", "No push was sent. Try again in a minute.".into()));
/// ```
#[must_use]
pub fn reason(outcome: &Outcome) -> (&'static str, String) {
    if outcome.skipped == Some("skipped_disabled") {
        let text = "Pushes are paused for everyone. Turn them back on in Push settings, then send the test again.";
        return ("paused", text.into());
    }
    if outcome.retry_after > 0 {
        let text = format!("This minute's sending limit is used up. Try again in {} seconds.", outcome.retry_after);
        return ("throttled", text);
    }
    if outcome.skipped == Some("no_device") {
        let text = "This account has no phone set up for pushes. Sign in to the app on a phone and allow \
                    notifications, then send the test again.";
        return ("no_device", text.into());
    }
    if outcome.failed > 0 {
        let text = "Firebase refused the push to your phone. Try again, or sign in to the app again on the phone \
                    to refresh it.";
        return ("failed", text.into());
    }
    ("unknown", "No push was sent. Try again in a minute.".into())
}

/// The answer to a delivery: the outcome when it reached a device, else
/// 400 with the [`reason`]'s sentence and the outcome plus `reason`.
///
/// ```
/// use notify::push::sender::Outcome;
/// use notify::push::test_push::answer;
/// assert!(answer(&Outcome { sent: 1, ..Outcome::default() }).is_ok());
/// assert!(answer(&Outcome { skipped: Some("no_device"), ..Outcome::default() }).is_err());
/// ```
///
/// # Errors
/// Nothing was sent.
pub fn answer(outcome: &Outcome) -> Result<Value, ApiError> {
    let mut shown = outcome.to_json();
    if outcome.sent > 0 {
        return Ok(shown);
    }
    let (code, text) = reason(outcome);
    if let Value::Object(map) = &mut shown {
        map.insert("reason".into(), json!(code));
    }
    Err(ApiError::BadRequest { message: Box::new(Text::general(text)), response: Box::new(shown) })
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
    let shown = answer(&outcome)?;
    Ok(ok_with(&Text::general("Test push sent to your devices."), &shown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_cause_that_applies_wins() {
        let code = |o: Outcome| reason(&o).0;
        let paused = Outcome { skipped: Some("skipped_disabled"), retry_after: 5, failed: 1, ..Outcome::default() };
        assert_eq!(code(paused), "paused");
        assert_eq!(code(Outcome { retry_after: 5, failed: 1, ..Outcome::default() }), "throttled");
        assert_eq!(code(Outcome { skipped: Some("no_device"), failed: 1, ..Outcome::default() }), "no_device");
        assert_eq!(code(Outcome { failed: 1, ..Outcome::default() }), "failed");
        assert_eq!(code(Outcome { skipped: Some("other"), ..Outcome::default() }), "unknown");
        let (_, text) = reason(&Outcome { skipped: Some("no_device"), ..Outcome::default() });
        assert_eq!(
            text,
            "This account has no phone set up for pushes. Sign in to the app on a phone and allow notifications, \
             then send the test again."
        );
        let (_, text) = reason(&Outcome { failed: 1, ..Outcome::default() });
        assert_eq!(
            text,
            "Firebase refused the push to your phone. Try again, or sign in to the app again on the phone to refresh it."
        );
    }

    #[test]
    fn nothing_sent_answers_the_outcome_with_its_reason() {
        let Err(ApiError::BadRequest { message, response }) = answer(&Outcome { retry_after: 3, ..Outcome::default() })
        else {
            unreachable!("nothing was sent")
        };
        assert_eq!(message.general, [json!("This minute's sending limit is used up. Try again in 3 seconds.")]);
        assert_eq!(
            response.to_string(),
            r#"{"sent":0,"failed":0,"skipped":{},"deferred":0,"retry_after":3,"reason":"throttled"}"#
        );
        assert_eq!(answer(&Outcome { sent: 1, ..Outcome::default() }).unwrap()["sent"], json!(1));
    }
}
