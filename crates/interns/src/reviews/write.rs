//! Submitting and editing a monthly review (Django
//! `InternMonthlyReviewAPI.post`, `.patch` and `InternMonthlyReviewSerializer`).
//!
//! Only while the window is open, which the server works out. A rejected
//! review is replaced as a whole and goes back for review; a pending or
//! approved one answers 409. The write holds the user's row and the
//! review's row locked; the unique key `(user_id, year, month)` answers a
//! racing second submit with 409.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::db::{NO_USER, lock_user};
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors, integer_field};
use platform::json_text::JsonText;
use platform::py;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::store::{Stored, fresh, insert, resubmit};
use super::window::{self, Window};
use super::{Row, SELECT, month_tasks, render_one};
use crate::member;
use crate::model::{PENDING, REJECTED};
use crate::timesheets::form::field_error;
use crate::{InternsState, access};

/// The body keys, in Django's field order.
const FIELDS: [&str; 8] = [
    "monthly_review",
    "rating",
    "learnings",
    "challenges_faced",
    "next_month_plan",
    "blockers",
    "leave_days",
    "suggestions",
];
/// The answers kept in `task_remarks`, with their labels in the text.
const REMARKS: [(&str, &str); 3] =
    [("learnings", "Learnings"), ("challenges_faced", "Challenges Faced"), ("next_month_plan", "Next Month Plan")];
/// `monthly_review`.
const TEXT: CharSpec = CharSpec::optional(5000);
/// The other text answers.
const ANSWER: CharSpec = CharSpec::optional(2000);
/// The refusal of a review with no text at all.
pub const NO_TEXT: &str = "Write your monthly review, or fill in learnings, challenges faced or next month's plan.";

/// The fields a body sent, valid; `Some(None)` is an explicit null or blank.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Answers {
    /// `monthly_review`.
    pub monthly_review: Option<Option<String>>,
    /// `rating`, 1 to 5.
    pub rating: Option<Option<i64>>,
    /// `learnings`, `challenges_faced`, `next_month_plan`, as sent.
    pub remarks: Vec<(&'static str, Option<String>)>,
    /// `blockers`.
    pub blockers: Option<Option<String>>,
    /// `suggestions`.
    pub suggestions: Option<Option<String>>,
}

/// The serializer's fields (`leave_days` is accepted and dropped).
///
/// # Errors
/// The unknown keys, else every field's errors.
pub fn read(body: &Body) -> Result<Answers, Errors> {
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e);
    }
    let mut e = Errors::default();
    let mut a = Answers::default();
    let text = |key: &'static str, spec: &CharSpec, e: &mut Errors| match body.get(key) {
        None => None,
        Some(_) => body.char(key, spec, false).map_err(|m| e.add(key, m)).ok(),
    };
    a.monthly_review = text("monthly_review", &TEXT, &mut e);
    match body.get("rating") {
        None => {}
        Some(Value::Null) => a.rating = Some(None),
        Some(v) => match integer_field(v, Some(1), Some(5)) {
            Ok(n) => a.rating = Some(Some(n)),
            Err(m) => e.add("rating", m),
        },
    }
    for (key, _) in REMARKS {
        if let Some(v) = text(key, &ANSWER, &mut e) {
            a.remarks.push((key, v));
        }
    }
    a.blockers = text("blockers", &ANSWER, &mut e);
    a.suggestions = text("suggestions", &ANSWER, &mut e);
    if e.is_empty() { Ok(a) } else { Err(e) }
}

/// `_build_review_text`: `"Label: answer"` for each answer given, joined by
/// a blank line.
///
/// ```
/// use serde_json::json;
/// let r = json!({"rating": 4, "learnings": "Rust", "challenges_faced": null, "next_month_plan": "Tests"});
/// assert_eq!(interns::reviews::write::review_text(r.as_object().unwrap()), "Learnings: Rust\n\nNext Month Plan: Tests");
/// ```
pub fn review_text(remarks: &Map<String, Value>) -> String {
    let parts: Vec<String> = REMARKS
        .iter()
        .filter_map(|(key, label)| {
            remarks.get(*key).filter(|v| py::truthy(v)).map(|v| format!("{label}: {}", py::to_str(v)))
        })
        .collect();
    parts.join("\n\n")
}

/// `validate()`: the stored text and `task_remarks`. On an edit
/// (`editing` = the stored remarks and text) unsent answers keep their
/// values, and generated text follows the answers.
///
/// # Errors
/// [`NO_TEXT`] under `monthly_review`.
pub fn validate(
    a: &Answers,
    editing: Option<(&Map<String, Value>, &str)>,
) -> Result<(String, Map<String, Value>), Errors> {
    let empty = Map::new();
    let old = editing.map_or(&empty, |(old, _)| old);
    let mut remarks = Map::new();
    remarks.insert("rating".into(), old.get("rating").cloned().unwrap_or(Value::Null));
    for (key, _) in REMARKS {
        remarks.insert(key.into(), old.get(key).cloned().unwrap_or(Value::Null));
    }
    if let Some(rating) = a.rating {
        remarks.insert("rating".into(), json!(rating));
    }
    for (key, value) in &a.remarks {
        remarks.insert((*key).into(), value.as_deref().filter(|v| !v.is_empty()).map_or(Value::Null, |v| json!(v)));
    }
    let mut text = a.monthly_review.clone().flatten().map(|t| py::strip(&t).to_owned()).unwrap_or_default();
    if text.is_empty() {
        text = match editing {
            Some((old, stored)) if a.monthly_review.is_none() => {
                if stored == review_text(old) {
                    review_text(&remarks)
                } else {
                    stored.to_owned()
                }
            }
            _ => review_text(&remarks),
        };
    }
    if text.is_empty() {
        return Err(field_error("monthly_review", NO_TEXT));
    }
    Ok((text, remarks))
}

/// `_window_closed_response`.
fn closed(w: &Window) -> ApiError {
    let text = format!(
        "The monthly review window is closed. The {} review opens on {} and closes on {}.",
        w.label(),
        crate::model::day(w.opens_on),
        crate::model::day(w.closes_on)
    );
    ApiError::BadRequest { message: Box::new(Message::general(text)), response: Box::new(json!({"window": w.json()})) }
}

/// `_duplicate_review_response`.
pub(super) fn duplicate(w: &Window) -> ApiError {
    ApiError::Conflict(Box::new(Message::general(format!("A review for {} has already been submitted.", w.label()))))
}

/// The review row locked by this transaction.
async fn locked(conn: &mut MySqlConnection, filter: &str, args: (&str, &str, &str)) -> sqlx::Result<Option<Row>> {
    let sql = format!("{SELECT} WHERE {filter} ORDER BY r.id LIMIT 1 FOR UPDATE");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(args.0).bind(args.1).bind(args.2).fetch_optional(conn).await
}

/// `POST monthly-reviews/`: submits (or resubmits a rejected) review for
/// the open window's month.
pub async fn submit(
    State(st): State<InternsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let today = st.ist_today();
    let link = member::current(&mut *st.core.pool.acquire().await?, me).await?;
    if let Some(e) = member::working_error(link.as_ref(), today) {
        return Err(ApiError::bad(e));
    }
    let link_team = link.map(|l| l.team_id);
    let w = window::current(today);
    if !w.is_open {
        return Err(closed(&w));
    }
    let now = st.now();
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, me).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let (year, month) = (w.year.to_string(), w.month.to_string());
    let existing = locked(&mut tx, "r.user_id = ? AND r.year = ? AND r.month = ?", (me, &year, &month)).await?;
    if existing.as_ref().is_some_and(|r| r.status != REJECTED) {
        return Err(duplicate(&w));
    }
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let a = read(&body).map_err(Errors::into_response_error)?;
    let (text, remarks) = validate(&a, None).map_err(Errors::into_response_error)?;
    let tasks = Value::Array(month_tasks(&st.core.pool, me, &w, true, "final_status").await?);
    let (blockers, suggestions) = (a.blockers.clone().flatten(), a.suggestions.clone().flatten());
    let answers = Stored {
        text: &text,
        remarks: Value::Object(remarks.clone()).to_string(),
        tasks: tasks.to_string(),
        blockers: blockers.as_deref(),
        suggestions: suggestions.as_deref(),
        me,
        now,
    };
    let (row, message) = if let Some(old) = existing {
        (resubmit(&mut tx, old, &answers).await?, "Monthly review resubmitted successfully.")
    } else {
        let row = fresh(me, link_team, &w, now);
        insert(&mut tx, &row, &w, &answers).await?;
        (row, "Monthly review submitted successfully.")
    };
    tx.commit().await?;
    let row = Row {
        monthly_review: text,
        task_remarks: Some(JsonText(Value::Object(remarks))),
        tasks_completed: Some(JsonText(tasks)),
        blockers,
        suggestions,
        updated_at: now,
        ..row
    };
    Ok(ok_with(&Message::general(message), &render_one(&st.core.pool, row).await?))
}

/// `PATCH monthly-reviews/{id}/`: edits a pending review while its window
/// is open; unsent answers keep their values.
pub async fn edit(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let today = st.ist_today();
    let link = member::current(&mut *st.core.pool.acquire().await?, me).await?;
    if let Some(e) = member::working_error(link.as_ref(), today) {
        return Err(ApiError::bad(e));
    }
    let w = window::current(today);
    let now = st.now();
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, me).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let review = locked(&mut tx, "r.id = ? AND r.user_id = ? AND r.status = ?", (&id, me, PENDING))
        .await?
        .ok_or_else(|| ApiError::bad("Pending monthly review not found."))?;
    if !w.is_open || (review.year, review.month) != (i64::from(w.year), i64::from(w.month)) {
        return Err(ApiError::bad("This review can no longer be edited; its submission window has closed."));
    }
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let a = read(&body).map_err(Errors::into_response_error)?;
    let old = review.task_remarks.as_ref().and_then(|j| j.0.as_object().cloned()).unwrap_or_default();
    let (text, remarks) = validate(&a, Some((&old, &review.monthly_review))).map_err(Errors::into_response_error)?;
    let tasks = Value::Array(month_tasks(&st.core.pool, me, &w, true, "final_status").await?);
    let blockers = a.blockers.clone().unwrap_or_else(|| review.blockers.clone());
    let suggestions = a.suggestions.clone().unwrap_or_else(|| review.suggestions.clone());
    sqlx::query(
        "UPDATE intern_monthly_review SET monthly_review = ?, task_remarks = CAST(? AS JSON), \
         tasks_completed = CAST(? AS JSON), blockers = ?, suggestions = ?, updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&text)
    .bind(Value::Object(remarks.clone()).to_string())
    .bind(tasks.to_string())
    .bind(&blockers)
    .bind(&suggestions)
    .bind(me)
    .bind(now)
    .bind(&review.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let row = Row {
        monthly_review: text,
        task_remarks: Some(JsonText(Value::Object(remarks))),
        tasks_completed: Some(JsonText(tasks)),
        blockers,
        suggestions,
        updated_at: now,
        ..review
    };
    Ok(ok_with(&Message::general("Monthly review updated successfully."), &render_one(&st.core.pool, row).await?))
}

#[cfg(test)]
mod tests;
