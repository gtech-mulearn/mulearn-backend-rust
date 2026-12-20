//! The review body, checked in Django's order (`AdminTaskApprovalAPI.patch`):
//! the action, the Admin-only overrides, the reason, `expected_updated_at`.

use chrono::{NaiveDateTime, Timelike};
use platform::dateparse::parse_datetime;
use platform::envelope::ApiError;
use platform::form::Body;
use platform::py;
use serde_json::Value;

use super::coded;
use crate::changes::{Changes, Val};
use crate::rules::INT_MAX;

/// The overrides only Admins may send, approving.
pub const ADMIN_KEYS: [&str; 4] = ["usage_count", "variable_karma", "bonus_karma", "bonus_time"];

/// A reviewer's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The task goes live.
    Approve,
    /// The task is turned down.
    Reject,
    /// The submitter must change the task.
    RequestChanges,
}

impl Verdict {
    /// The `action` text as Django accepts it: exact, a string.
    pub fn parse(v: Option<&Value>) -> Option<Self> {
        match v.and_then(Value::as_str)? {
            "approve" => Some(Self::Approve),
            "reject" => Some(Self::Reject),
            "request_changes" => Some(Self::RequestChanges),
            _ => None,
        }
    }

    /// The `approval_status` it sets.
    pub fn status(self) -> &'static str {
        match self {
            Self::Approve => "approved",
            Self::Reject => "rejected",
            Self::RequestChanges => "changes_requested",
        }
    }
}

/// A checked review body.
#[derive(Debug)]
pub struct Review {
    /// The decision.
    pub verdict: Verdict,
    /// Admin overrides, in Django's order.
    pub overrides: Changes,
    /// The stripped reason (not for an approval).
    pub reason: Option<String>,
    /// The `updated_at` the reviewer saw, to the second (W2-TSK-8).
    pub expected: Option<NaiveDateTime>,
}

const NOT_DATETIME: &str = "expected_updated_at must be a valid ISO-8601 datetime.";

/// Django's `_parse_strict_int`: an integer, or base-10 text, in
/// `[min, INT_MAX]`; never a boolean or a float.
pub fn strict_int(v: &Value, field: &str, min: i64) -> Result<i64, String> {
    let kind = || format!("{field} must be an integer >= {min}.");
    let parsed: i128 = match v {
        Value::Number(n) if n.is_i64() || n.is_u64() => n.as_i64().map_or(i128::MAX, i128::from),
        Value::String(s) => {
            let s = py::strip(s);
            let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(kind());
            }
            s.parse().unwrap_or(i128::MAX)
        }
        _ => return Err(kind()),
    };
    if parsed < i128::from(min) || parsed > i128::from(INT_MAX) {
        return Err(format!("{field} must be between {min} and {INT_MAX}."));
    }
    i64::try_from(parsed).map_err(|_| kind())
}

/// Django's `_parse_admin_approval_overrides`: the first error, or the
/// columns to set.
pub fn overrides(body: &Body) -> Result<Changes, String> {
    let mut out = Changes::default();
    if let Some(v) = body.get("usage_count") {
        out.put("usage_count", Val::Int(Some(strict_int(v, "usage_count", 1)?)));
    }
    if let Some(v) = body.get("variable_karma") {
        let flag = match v {
            Value::Bool(b) => Some(*b),
            Value::String(s) => match py::strip(s).to_lowercase().as_str() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            _ => None,
        };
        out.put("variable_karma", Val::Bool(flag.ok_or("variable_karma must be a boolean.")?));
    }
    if let Some(v) = body.get("bonus_karma") {
        let karma = if v.is_null() { 0 } else { strict_int(v, "bonus_karma", 0)? };
        out.put("bonus_karma", Val::Int(Some(karma)));
    }
    if let Some(v) = body.get("bonus_time") {
        let time = match v {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            _ => Some(parse_datetime(&py::to_str(v)).ok_or("bonus_time must be a valid ISO-8601 datetime.")?),
        };
        out.put("bonus_time", Val::Time(time));
    }
    Ok(out)
}

/// The reason `verdict` needs, stripped; `None` for an approval.
fn reason(body: &Body, verdict: Verdict) -> Result<Option<String>, ApiError> {
    let missing = match verdict {
        Verdict::Approve => return Ok(None),
        Verdict::Reject => "A rejection reason is required.",
        Verdict::RequestChanges => "A reason describing the requested changes is required.",
    };
    match body.get("reason").and_then(Value::as_str).map(py::strip) {
        Some(text) if !text.is_empty() => Ok(Some(text.to_owned())),
        _ => Err(coded(missing, "REASON_REQUIRED")),
    }
}

/// The `expected_updated_at` sent, to the second.
fn expected(body: &Body) -> Result<Option<NaiveDateTime>, ApiError> {
    match body.get("expected_updated_at") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => {
            parse_datetime(py::strip(s)).map(|t| Some(to_second(t))).ok_or_else(|| ApiError::bad(NOT_DATETIME))
        }
        Some(_) => Err(ApiError::bad(NOT_DATETIME)),
    }
}

/// `t` without its fraction: `updated_at` is stored to the second.
pub fn to_second(t: NaiveDateTime) -> NaiveDateTime {
    t.with_nanosecond(0).unwrap_or(t)
}

/// Reads the body of a reviewer who is an Admin when `admin`.
pub fn read(body: &Body, admin: bool) -> Result<Review, ApiError> {
    let verdict = Verdict::parse(body.get("action"))
        .ok_or_else(|| coded("Invalid action. Must be 'approve', 'reject', or 'request_changes'.", "INVALID_ACTION"))?;
    let mut overrides = Changes::default();
    if ADMIN_KEYS.iter().any(|k| body.get(k).is_some()) {
        if !admin {
            return Err(ApiError::Forbidden(
                "Only Admins can set usage_count, variable_karma, bonus_karma, or bonus_time.".into(),
            ));
        }
        if verdict != Verdict::Approve {
            return Err(ApiError::bad("Task configuration overrides can only be applied when approving."));
        }
        overrides = self::overrides(body).map_err(ApiError::bad)?;
    }
    Ok(Review { verdict, overrides, reason: reason(body, verdict)?, expected: expected(body)? })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: Value) -> Body {
        let Value::Object(map) = v else { panic!("object expected") };
        Body::from_json(map)
    }

    fn general(err: ApiError) -> (u16, String) {
        match err {
            ApiError::BadRequest { message, .. } => (400, message.general[0].as_str().unwrap_or_default().to_owned()),
            ApiError::Forbidden(text) => (403, text),
            other => (0, format!("{other:?}")),
        }
    }

    #[test]
    fn strict_int_follows_django() {
        assert_eq!(strict_int(&json!(5), "n", 1), Ok(5));
        assert_eq!(strict_int(&json!(" +7 "), "n", 1), Ok(7));
        assert_eq!(strict_int(&json!(true), "n", 1), Err("n must be an integer >= 1.".into()));
        assert_eq!(strict_int(&json!(1.0), "n", 1), Err("n must be an integer >= 1.".into()));
        assert_eq!(strict_int(&json!("1e3"), "n", 1), Err("n must be an integer >= 1.".into()));
        assert_eq!(strict_int(&json!(null), "n", 0), Err("n must be an integer >= 0.".into()));
        assert_eq!(strict_int(&json!("-1"), "n", 0), Err("n must be between 0 and 2147483647.".into()));
        assert_eq!(strict_int(&json!(0), "n", 1), Err("n must be between 1 and 2147483647.".into()));
        assert_eq!(strict_int(&json!(2_147_483_648_u64), "n", 1), Err("n must be between 1 and 2147483647.".into()));
        assert!(strict_int(&json!("99999999999999999999999999999999999999999"), "n", 1).is_err());
        assert_eq!(strict_int(&json!(2_147_483_647), "n", 1), Ok(2_147_483_647));
    }

    #[test]
    fn overrides_parse_each_key() {
        let got = overrides(&body(json!({
            "bonus_time": "2026-08-14T10:00:00+05:30", "bonus_karma": null, "variable_karma": " TRUE ", "usage_count": "3"
        })))
        .unwrap_or_default();
        let cols: Vec<&str> = got.set.iter().map(|(c, _)| *c).collect();
        assert_eq!(cols, ADMIN_KEYS);
        assert_eq!(got.get("usage_count"), Some(&Val::Int(Some(3))));
        assert_eq!(got.get("variable_karma"), Some(&Val::Bool(true)));
        assert_eq!(got.get("bonus_karma"), Some(&Val::Int(Some(0))));
        assert_eq!(got.get("bonus_time"), Some(&Val::Time(parse_datetime("2026-08-14T04:30:00"))));
        let cleared = overrides(&body(json!({"bonus_time": ""}))).unwrap_or_default();
        assert_eq!(cleared.get("bonus_time"), Some(&Val::Time(None)));
        assert_eq!(
            overrides(&body(json!({"variable_karma": 1}))).err().as_deref(),
            Some("variable_karma must be a boolean.")
        );
        assert_eq!(
            overrides(&body(json!({"bonus_time": 5}))).err().as_deref(),
            Some("bonus_time must be a valid ISO-8601 datetime.")
        );
    }

    #[test]
    fn checks_run_in_django_order() {
        let read_err = |v: Value, admin: bool| general(read(&body(v), admin).err().unwrap_or(ApiError::NotFound));
        assert_eq!(read_err(json!({"action": "APPROVE"}), true).0, 400);
        assert_eq!(read_err(json!({"action": "reject", "usage_count": 1}), false).0, 403);
        assert_eq!(
            read_err(json!({"action": "reject", "usage_count": 1}), true).1,
            "Task configuration overrides can only be applied when approving."
        );
        assert_eq!(
            read_err(json!({"action": "approve", "usage_count": 0}), true).1,
            "usage_count must be between 1 and 2147483647."
        );
        assert_eq!(read_err(json!({"action": "reject", "reason": "  "}), true).1, "A rejection reason is required.");
        assert_eq!(
            read_err(json!({"action": "request_changes", "reason": 5}), true).1,
            "A reason describing the requested changes is required."
        );
        assert_eq!(read_err(json!({"action": "approve", "expected_updated_at": 5}), true).1, NOT_DATETIME);
        assert_eq!(read_err(json!({"action": "approve", "expected_updated_at": "x"}), true).1, NOT_DATETIME);
    }

    #[test]
    fn a_good_body_reads() {
        let r = read(
            &body(json!({"action": "reject", "reason": " no ", "expected_updated_at": "2026-08-14T10:00:05.9Z"})),
            false,
        );
        let r = r.unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(r.verdict.status(), "rejected");
        assert_eq!(r.reason.as_deref(), Some("no"));
        assert_eq!(r.expected, parse_datetime("2026-08-14T10:00:05"));
        assert_eq!(r.overrides.set.len(), 0);
        let a = read(&body(json!({"action": "approve", "reason": "ignored", "expected_updated_at": ""})), false);
        let a = a.unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!((a.verdict, a.reason, a.expected), (Verdict::Approve, None, None));
        assert_eq!(Verdict::RequestChanges.status(), "changes_requested");
    }
}
