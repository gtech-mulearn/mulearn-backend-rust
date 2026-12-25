//! Submitting and editing a timesheet (Django `InternTimesheetAPI.post`,
//! `.patch`, the serializers' `validate`, `create` and
//! `activity.log_daily_timesheet_activity`).
//!
//! A write locks the intern's user row first, so two submits for one day
//! queue; the unique key on `(user_id, entry_date)` answers the second with
//! 409. Task status writes set `updated_at` and `updated_by` (W4-INT-15),
//! one statement per status.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::{Duration, NaiveDateTime};
use platform::audit::{self, Action};
use platform::auth::AuthUser;
use platform::db::{NO_USER, lock_user};
use platform::envelope::{ApiError, ApiResult, Message, ok_message};
use platform::form::{Body, Errors};
use platform::sql::{Arg, fetch_in, query_in};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::form::{self, Entry, Fields, check_hours, field_error, snapshot};
use crate::karma::{self, Activity};
use crate::member;
use crate::model::{
    COMPLETED, DAILY_LOG_HASHTAG, DAILY_LOG_KARMA, DAILY_LOG_SOURCE, NOT_ACTIVE, NOT_STARTED, ON_LEAVE,
};
use crate::{InternsState, access};

/// A timesheet stays editable until the end of the second day after its date.
pub const EDIT_GRACE_DAYS: i64 = 2;

/// The 409 for a second timesheet on one day.
fn duplicate() -> ApiError {
    ApiError::Conflict(Box::new(Message::general("Timesheet for this date already exists.")))
}

/// A task the entries name.
#[derive(sqlx::FromRow)]
struct Named {
    id: String,
    title: String,
    is_verified: Option<bool>,
    output_link: Option<String>,
}

/// The serializers' task checks, in entry order: no task twice, each the
/// caller's, none verified, COMPLETED only with an output link. Returns
/// each task's title.
///
/// # Errors
/// Django's message under `task`, or a failed query.
async fn check_entries(conn: &mut MySqlConnection, me: &str, entries: &[Entry]) -> ApiResult<HashMap<String, String>> {
    let ids: Vec<&str> = entries.iter().map(|e| e.task_id.as_str()).collect();
    let found: Vec<Named> = fetch_in(
        &mut *conn,
        "SELECT id, title, is_verified, output_link FROM intern_task WHERE assigned_to = ? AND id IN ({ids})",
        &[Arg::Str(me.to_owned())],
        &ids,
    )
    .await?;
    let found: HashMap<&str, &Named> = found.iter().map(|t| (t.id.as_str(), t)).collect();
    let fail = |text: String| field_error("task", text).into_response_error();
    let mut seen = HashSet::new();
    for e in entries {
        if !seen.insert(e.task_id.as_str()) {
            return Err(fail(format!("Duplicate task_id '{}' in submission.", e.task_id)));
        }
        let Some(task) = found.get(e.task_id.as_str()) else {
            return Err(fail(format!("Task '{}' is not assigned to you or does not exist.", e.task_id)));
        };
        if task.is_verified == Some(true) {
            return Err(fail(format!("Task '{}' is already verified and cannot be modified.", task.title)));
        }
        if e.status == COMPLETED && task.output_link.as_deref().is_none_or(str::is_empty) {
            return Err(fail(format!(
                "Task '{}' requires an output_link before marking COMPLETED. Use the task submit endpoint first.",
                task.title
            )));
        }
    }
    Ok(found.values().map(|t| (t.id.clone(), t.title.clone())).collect())
}

/// Sets each entry's task to its status, one statement per status.
async fn set_statuses(conn: &mut MySqlConnection, me: &str, entries: &[Entry], at: NaiveDateTime) -> sqlx::Result<()> {
    let mut by_status: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in entries {
        by_status.entry(e.status.as_str()).or_default().push(e.task_id.as_str());
    }
    for (status, ids) in by_status {
        let before = [Arg::Str(status.to_owned()), Arg::Str(me.to_owned()), Arg::Time(at), Arg::Str(me.to_owned())];
        query_in(
            "UPDATE intern_task SET status = ?, updated_by = ?, updated_at = ? WHERE assigned_to = ? AND id IN ({ids})",
            &before,
            &ids,
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// `POST timesheets/`: today's or yesterday's timesheet (in India), with the
/// day's task updates; a 0-karma Quest Log row goes with it.
pub async fn create(
    State(st): State<InternsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let mut conn = st.core.pool.acquire().await?;
    let link = member::current(&mut conn, me).await?.ok_or_else(|| ApiError::bad(NOT_ACTIVE))?;
    if link.intern_status == ON_LEAVE {
        return Err(ApiError::bad("You are currently on approved leave and cannot submit a timesheet."));
    }
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let f = form::read(&body, false).map_err(Errors::into_response_error)?;
    let (Some(entry_date), Some(description), Some(hours)) = (f.entry_date, f.description.clone(), f.hours.clone())
    else {
        return Err(ApiError::internal(std::io::Error::other("a valid submit has its required fields")));
    };
    let today = st.ist_today();
    if entry_date > today {
        return Err(field_error("entry_date", "Future dates are not allowed.").into_response_error());
    }
    if entry_date < today - Duration::days(1) {
        return Err(
            field_error("entry_date", "Timesheets can only be submitted for today or yesterday.").into_response_error()
        );
    }
    check_hours(&hours).map_err(Errors::into_response_error)?;
    let taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM intern_daily_timesheet WHERE user_id = ? AND entry_date = ?)")
            .bind(me)
            .bind(entry_date)
            .fetch_one(&mut *conn)
            .await?;
    if taken {
        return Err(duplicate());
    }
    let entries = f.task.clone().flatten().unwrap_or_default();
    let titles = check_entries(&mut conn, me, &entries).await?;
    let team_id = member::timesheet_gate(&mut conn, Some(&link), entry_date, today).await?.map_err(ApiError::bad)?;
    drop(conn);

    let now = st.now();
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, me).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    set_statuses(&mut tx, me, &entries, now).await?;
    let task = (!entries.is_empty()).then(|| snapshot(&entries, |id| titles.get(id).cloned().unwrap_or_default()));
    let inserted = sqlx::query(
        "INSERT INTO intern_daily_timesheet (id, user_id, team_id, entry_date, description, hours, task, blockers, \
         end_of_day_note, edit_reason, reviewed_by, reviewed_at, review_note, created_by, created_at, updated_by, \
         updated_at) VALUES (?, ?, ?, ?, ?, ?, CAST(? AS JSON), ?, ?, NULL, NULL, NULL, NULL, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(me)
    .bind(&team_id)
    .bind(entry_date)
    .bind(&description)
    .bind(&hours.text)
    .bind(task.map(|t| t.to_string()))
    .bind(f.blockers.flatten())
    .bind(f.end_of_day_note.flatten())
    .bind(me)
    .bind(now)
    .bind(me)
    .bind(now)
    .execute(&mut *tx)
    .await;
    match inserted {
        Err(e) if e.as_database_error().is_some_and(sqlx::error::DatabaseError::is_unique_violation) => {
            return Err(duplicate());
        }
        other => other?,
    };
    let activity = Activity {
        user_id: me,
        karma: DAILY_LOG_KARMA,
        source: DAILY_LOG_SOURCE,
        hashtag: DAILY_LOG_HASHTAG,
        actor: me,
        team_id: Some(&team_id),
        task_id: None,
        at: now,
    };
    karma::log(&mut tx, activity).await?;
    tx.commit().await?;
    Ok(ok_message("Timesheet submitted successfully."))
}

/// What an edit changes: `(field, old, new)` in Django's field order.
///
/// ```
/// use interns::timesheets::write::changes;
/// use interns::timesheets::form::Fields;
/// let f = Fields { blockers: Some(Some("x".into())), ..Fields::default() };
/// let row = (None, "d", "8.00", None, None);
/// assert_eq!(changes(&f, row, None).len(), 1);
/// assert!(changes(&Fields::default(), row, None).is_empty());
/// ```
pub fn changes(
    f: &Fields,
    (old_task, old_description, old_hours, old_blockers, old_note): (
        Option<&Value>,
        &str,
        &str,
        Option<&str>,
        Option<&str>,
    ),
    new_task: Option<Value>,
) -> Vec<(&'static str, Value, Value)> {
    let mut out = Vec::new();
    if f.task.is_some() && old_task != new_task.as_ref() {
        out.push(("task", old_task.cloned().unwrap_or(Value::Null), new_task.unwrap_or(Value::Null)));
    }
    if let Some(d) = f.description.as_deref().filter(|d| *d != old_description) {
        out.push(("description", json!(old_description), json!(d)));
    }
    if let Some(h) = &f.hours
        && crate::form::decimal(&json!(old_hours), 4).map_or(true, |old| old.hundredths != h.hundredths)
    {
        out.push(("hours", json!(old_hours), json!(h.text)));
    }
    for (key, new, old) in [("blockers", &f.blockers, old_blockers), ("end_of_day_note", &f.end_of_day_note, old_note)]
    {
        if let Some(new) = new
            && new.as_deref() != old
        {
            out.push((key, json!(old), json!(new)));
        }
    }
    out
}

/// `PATCH timesheets/{id}/`: edits the caller's timesheet until the end of
/// the second day after its date, with a reason; the date never changes.
pub async fn edit(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let mut conn = st.core.pool.acquire().await?;
    let row = super::own(&mut conn, me, &id).await?.ok_or_else(|| ApiError::bad(super::NOT_FOUND))?;
    let today = st.ist_today();
    let link = member::current(&mut conn, me).await?;
    member::timesheet_gate(&mut conn, link.as_ref(), row.entry_date, today).await?.map_err(ApiError::bad)?;
    if today > row.entry_date + Duration::days(EDIT_GRACE_DAYS) {
        return Err(ApiError::bad("The edit window for this timesheet has closed."));
    }
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let f = form::read(&body, true).map_err(Errors::into_response_error)?;
    let Some(Some(reason)) = f.edit_reason.clone().filter(|r| r.as_deref().is_some_and(|r| !r.is_empty())) else {
        return Err(field_error("edit_reason", "edit_reason is mandatory for all modifications.").into_response_error());
    };
    if f.entry_date.is_some_and(|d| d != row.entry_date) {
        return Err(field_error("entry_date", "entry_date cannot be changed.").into_response_error());
    }
    if let Some(h) = &f.hours {
        check_hours(h).map_err(Errors::into_response_error)?;
    }
    let entries = f.task.clone().flatten();
    let titles = check_entries(&mut conn, me, entries.as_deref().unwrap_or_default()).await?;
    drop(conn);
    let new_task = entries.as_ref().map(|e| snapshot(e, |id| titles.get(id).cloned().unwrap_or_default()));
    let old_task = row.task.as_ref().map(|t| &t.0);
    let old = (
        old_task,
        row.description.as_str(),
        row.hours.as_str(),
        row.blockers.as_deref(),
        row.end_of_day_note.as_deref(),
    );
    let changed = changes(&f, old, new_task.clone());
    if changed.is_empty() {
        return Err(ApiError::bad("No editable fields provided or no changes detected."));
    }
    let now = st.now();
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, me).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let (mut old_data, mut new_data) = (Map::new(), Map::new());
    let mut sets = vec!["edit_reason = ?".to_owned(), "updated_by = ?".to_owned(), "updated_at = ?".to_owned()];
    let mut args = vec![Arg::Str(reason.clone()), Arg::Str(me.to_owned()), Arg::Time(now)];
    for (field, before, after) in changed {
        match field {
            "task" => {
                let kept: HashSet<&str> = entries.iter().flatten().map(|e| e.task_id.as_str()).collect();
                let removed: Vec<String> =
                    task_ids(old_task).into_iter().filter(|t| !kept.contains(t.as_str())).collect();
                reset(&mut tx, me, &removed, now).await?;
                set_statuses(&mut tx, me, entries.as_deref().unwrap_or_default(), now).await?;
                sets.push("task = CAST(? AS JSON)".into());
                args.push(Arg::MaybeStr(new_task.as_ref().map(Value::to_string)));
            }
            "hours" => {
                sets.push("hours = ?".into());
                args.push(Arg::Str(after.as_str().unwrap_or_default().to_owned()));
            }
            _ => {
                sets.push(format!("{field} = ?"));
                args.push(Arg::MaybeStr(after.as_str().map(str::to_owned)));
            }
        }
        old_data.insert(field.to_owned(), before);
        new_data.insert(field.to_owned(), after);
    }
    args.push(Arg::Str(row.id.clone()));
    let sql = format!("UPDATE intern_daily_timesheet SET {} WHERE id = ?", sets.join(", "));
    platform::sql::execute(&mut tx, sql, args).await?;
    let entry = audit::Entry {
        action: Action::InternTimesheetEdit,
        actor_id: me,
        subject_id: Some(me),
        ig_id: None,
        entity_name: "intern_daily_timesheet",
        entity_id: &row.id,
        old_data: Some(Value::Object(old_data)),
        new_data: Some(Value::Object(new_data)),
        remarks: Some(reason),
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    Ok(ok_message("Timesheet updated successfully."))
}

/// The task ids of a stored snapshot.
fn task_ids(snapshot: Option<&Value>) -> Vec<String> {
    let items = snapshot.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    items.iter().filter_map(|t| t.get("task_id").map(platform::py::to_str)).collect()
}

/// Tasks taken off a timesheet go back to NOT_STARTED, unless verified.
async fn reset(conn: &mut MySqlConnection, me: &str, ids: &[String], at: NaiveDateTime) -> sqlx::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let before = [Arg::Str(NOT_STARTED.to_owned()), Arg::Str(me.to_owned()), Arg::Time(at), Arg::Str(me.to_owned())];
    query_in(
        "UPDATE intern_task SET status = ?, updated_by = ?, updated_at = ? \
         WHERE assigned_to = ? AND is_verified = 0 AND id IN ({ids})",
        &before,
        ids,
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_ids_are_read_as_text() {
        let v = json!([{"task_id": "a"}, {"task_id": 5}, {"x": 1}]);
        assert_eq!(task_ids(Some(&v)), ["a", "5"]);
        assert_eq!(task_ids(None), Vec::<String>::new());
        assert_eq!(task_ids(Some(&json!("x"))), Vec::<String>::new());
    }

    #[test]
    fn edits_report_only_what_changes() {
        let f = Fields {
            task: Some(None),
            description: Some("same".into()),
            hours: crate::form::decimal(&json!("8"), 4).ok(),
            end_of_day_note: Some(None),
            ..Fields::default()
        };
        let old_task = json!([{"task_id": "a"}]);
        let got = changes(&f, (Some(&old_task), "same", "8.00", None, Some("note")), None);
        let fields: Vec<&str> = got.iter().map(|c| c.0).collect();
        assert_eq!(fields, ["task", "end_of_day_note"]);
        assert_eq!(got[0].2, Value::Null);
        assert_eq!(got[1], ("end_of_day_note", json!("note"), Value::Null));
        let f = Fields { hours: crate::form::decimal(&json!("7.5"), 4).ok(), ..Fields::default() };
        assert_eq!(changes(&f, (None, "d", "8.00", None, None), None)[0], ("hours", json!("8.00"), json!("7.50")));
    }
}
