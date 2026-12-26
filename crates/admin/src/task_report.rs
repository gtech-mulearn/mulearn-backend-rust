//! Task reports (Django `api/dashboard/task_report/`, `TaskReportInfoView`):
//! the reports filed against a learner's karma message, and their status.
//!
//! The list answers the reporter's and the offender's full names and DRF
//! datetimes (W5-TRP-2; Django failed on any row). A status is one of
//! `PENDING`, `RESOLVED` or `REJECTED`, and each change writes a
//! `TASK_REPORT_STATUS` audit row (W5-TRP-4). `GET task-report/{id}/`,
//! `PUT task-report/` and `group-by-reporter/` always failed in Django and
//! are not served (W5-TRP-1, W5-TRP-3).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::{Body, CharSpec, Errors};
use platform::pagination::query_last;
use platform::permission::Permission;
use platform::time::{drf_datetime, now_micros, whole_second};
use serde_json::{Value, json};

use crate::AdminState;

/// The statuses a report can have.
pub const STATUSES: [&str; 3] = ["PENDING", "RESOLVED", "REJECTED"];

/// One listed report.
#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    reporter: String,
    offender: String,
    message_id: String,
    reason: String,
    proof_link: Option<String>,
    status: String,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

/// `GET task-report/`: every report in id order (the table's own order,
/// unpaged as in Django); `?status=` keeps one status, compared in SQL.
pub async fn list(State(st): State<AdminState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskReportManage).await?;
    let status = query_last(raw.as_deref(), "status").filter(|s| !s.is_empty());
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT t.id, ru.full_name AS reporter, ou.full_name AS offender, t.message_id, t.reason, t.proof_link, \
         t.status, t.created_at, t.updated_at FROM task_report t \
         JOIN `user` ru ON ru.id = t.reporter_id JOIN `user` ou ON ou.id = t.offender_id \
         WHERE (? IS NULL OR t.status = ?) ORDER BY t.id",
    )
    .bind(&status)
    .bind(&status)
    .fetch_all(&st.core.pool)
    .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "reporter": r.reporter,
                "offender": r.offender,
                "message_id": r.message_id,
                "reason": r.reason,
                "proof_link": r.proof_link,
                "status": r.status,
                "created_at": drf_datetime(r.created_at),
                "updated_at": drf_datetime(r.updated_at),
            })
        })
        .collect();
    Ok(ok(&data))
}

/// `TaskReportUpdateSerializer`'s check of a body: the new status, if
/// sent; `updated_by` is checked and ignored, as Django ignored it.
///
/// ```
/// use admin::task_report::status_of;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// assert_eq!(status_of(&body(json!({"status": " RESOLVED "}))), Ok(Some("RESOLVED".to_owned())));
/// assert_eq!(status_of(&body(json!({"updated_by": "x"}))), Ok(None));
/// let e = status_of(&body(json!({"status": "done", "updated_by": "", "x": 1}))).unwrap_err();
/// assert_eq!(serde_json::Value::Object(e.0), json!({"x": ["Unknown field."]}));
/// let e = status_of(&body(json!({"status": "done", "updated_by": ""}))).unwrap_err();
/// assert_eq!(
///     serde_json::Value::Object(e.0),
///     json!({"status": ["\"done\" is not a valid choice."], "updated_by": ["This field may not be blank."]})
/// );
/// ```
///
/// # Errors
/// The body's field errors.
pub fn status_of(body: &Body) -> Result<Option<String>, Errors> {
    if let Some(errors) = body.shape_errors().or_else(|| body.unknown_fields(&["status", "updated_by"])) {
        return Err(errors);
    }
    let mut errors = Errors::default();
    let status = match body.char("status", &CharSpec::text(20), false) {
        Ok(Some(s)) if !STATUSES.contains(&s.as_str()) => {
            errors.add("status", format!("\"{s}\" is not a valid choice."));
            None
        }
        Ok(s) => s,
        Err(e) => {
            errors.add("status", e);
            None
        }
    };
    if let Err(e) = body.char("updated_by", &CharSpec { max_length: None, ..CharSpec::text(0) }, false) {
        errors.add("updated_by", e);
    }
    if errors.is_empty() { Ok(status) } else { Err(errors) }
}

/// `PUT task-report/{report_id}/`: sets the status (when sent) and who
/// changed the report, and records the change.
pub async fn update(
    State(st): State<AdminState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskReportManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String)> =
        sqlx::query_as("SELECT status, offender_id FROM task_report WHERE id = ? FOR UPDATE")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((old, offender)) = found else { return Err(ApiError::bad("Report not found")) };
    let body = Body::parse(&headers, &bytes)?;
    let new = status_of(&body).map_err(Errors::into_message_error)?.unwrap_or_else(|| old.clone());
    sqlx::query("UPDATE task_report SET status = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&new)
        .bind(user.id())
        .bind(whole_second(now_micros()))
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        Entry {
            action: Action::TaskReportStatus,
            actor_id: user.id(),
            subject_id: Some(&offender),
            ig_id: None,
            entity_name: "task_report",
            entity_id: &id,
            old_data: Some(json!({"status": old})),
            new_data: Some(json!({"status": new})),
            remarks: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(ok_message("Report status updated successfully"))
}
