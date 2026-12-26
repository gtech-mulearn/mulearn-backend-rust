//! `ErrorGraphAPI` (`error_view.py`, `log_helper.py`): hits per logged
//! path, the last incident and the share of accounts named in the log.
//!
//! The heatmap is keyed by the logged path (Rust has no Django resolver),
//! `last_incident` is the newest entry and both incident values are `null`
//! for an empty log, where Django failed (W5-ERR-7).

use axum::extract::State;
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, ok};
use platform::permission::Permission;
use platform::time::{drf_aware, now_micros, whole_second};
use serde_json::{Value, json};

use super::parse::Log;
use crate::AdminState;

/// The graph's answer for `log` at `now` (whole seconds, as
/// `DateTimeUtils.get_current_utc_time()`), with `users` active accounts.
///
/// ```
/// use admin::error_log::{graph::summary, parse::read};
/// use chrono::NaiveDate;
/// let log = read("2026-12-20 10:00:00,250 ERROR EXCEPTION INFO:\nID: a\nTYPE: T\nMESSAGE: m\nMETHOD: GET\n\
///                 PATH: /x/\nAUTH: \n{\n    \"muid\": \"a@mulearn\",\n}\nBODY: \n{}\nTRACEBACK: t\n");
/// let now = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_opt(11, 0, 0).unwrap();
/// assert_eq!(
///     summary(&log, now, 8),
///     serde_json::json!({"heatmap": {"/x/": 1},
///                        "incident_info": {"last_incident": "2026-12-20T10:00:00.250000Z", "time_since_then": 3599.75},
///                        "affected_users": 12.5})
/// );
/// ```
pub fn summary(log: &Log, now: NaiveDateTime, users: i64) -> Value {
    let (last, since) = match log.last_incident() {
        Some(at) => {
            let micros = (now - at).num_microseconds().unwrap_or(i64::MAX);
            (json!(drf_aware(at, 0)), json!(micros as f64 / 1e6))
        }
        None => (Value::Null, Value::Null),
    };
    let affected = if users > 0 { (log.muids as f64 / users as f64) * 100.0 } else { 0.0 };
    json!({
        "heatmap": log.heatmap(),
        "incident_info": {"last_incident": last, "time_since_then": since},
        "affected_users": affected,
    })
}

/// `GET error-log/graph/`.
pub async fn graph(State(st): State<AdminState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ErrorLogManage).await?;
    let parsed = st.logs.parsed().await?;
    let users: i64 = sqlx::query_scalar(concat!("SELECT COUNT(*) FROM `user` u WHERE ", platform::active_user!()))
        .fetch_one(&st.core.pool)
        .await?;
    Ok(ok(&summary(&parsed.log, whole_second(now_micros()), users)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error_log::parse::read;

    #[test]
    fn an_empty_log_has_no_incident_and_no_accounts_means_zero() {
        let log = read("");
        let now = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
        assert_eq!(
            summary(&log, now, 0),
            json!({"heatmap": {}, "incident_info": {"last_incident": null, "time_since_then": null}, "affected_users": 0.0})
        );
    }
}
