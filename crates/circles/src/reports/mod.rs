//! Reports and their karma: each attendee's report ([`attendee`],
//! `LearningCircleAttendeeReportAPI`, views:592-690), the meeting creator's
//! minutes with the attendees' approval ([`meeting`],
//! `LearningCircleReportAPI`, views:719-859) and their CSV export
//! ([`export`], `LearningCircleReportExportAPI`, views:862-971).

pub mod attendee;
pub mod export;
pub mod meeting;

use axum::Router;
use axum::routing::get;
use serde_json::Value;

use crate::people::fits;
use crate::{CirclesState, PREFIX};

/// Every report route.
pub fn router() -> Router<CirclesState> {
    let p = PREFIX;
    Router::new()
        .route(
            &format!("{p}/meeting/attendee-report/{{meet_id}}/"),
            get(attendee::get).post(attendee::submit).delete(attendee::delete),
        )
        .route(
            &format!("{p}/meeting/report/{{meet_id}}/"),
            get(meeting::get).post(meeting::submit).delete(meeting::delete),
        )
        .route(&format!("{p}/meeting/report/export/{{meet_id}}/"), get(export::export))
}

/// A sent text the column `field` holds at most `max` characters of:
/// `None` when it is null or missing (W4-LC-3: Django stored any value,
/// and MySQL refused a long one with a 500).
///
/// ```
/// use circles::reports::text;
/// use serde_json::json;
/// assert_eq!(text("report", Some(&json!("ok")), 5), Ok(Some("ok".to_owned())));
/// assert_eq!(text("report", Some(&json!(null)), 5), Ok(None));
/// assert_eq!(text("report", None, 5), Ok(None));
/// assert_eq!(text("report", Some(&json!(7)), 5).unwrap_err(), "report: Not a valid string.");
/// assert!(text("report", Some(&json!("toolong")), 5).is_err());
/// ```
///
/// # Errors
/// Not a text, or longer than `max`.
pub fn text(field: &str, value: Option<&Value>, max: usize) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => fits(field, s, max).map(|()| Some(s.clone())),
        Some(_) => Err(format!("{field}: Not a valid string.")),
    }
}
