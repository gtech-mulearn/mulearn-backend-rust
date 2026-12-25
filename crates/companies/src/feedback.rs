//! `POST feedback/` (Django `CompanyFeedbackAPI` and
//! `_resolve_feedback_target`, feedback_views.py:12-133): a learner rates a
//! finished interaction with a company, once.
//!
//! The body is `interaction_type` (`JOB`, `TASK`, `EVENT` or `SESSION`),
//! `entity_id`, `rating` (Python's `int()`, 1 to 5) and an optional
//! `comment` of at most 1000 characters (W4-COM-19). The caller must have
//! taken part: a final outcome on their application, an approved log on the
//! company's task, an active ticket to the company's event, or a mentee seat
//! in its completed session. A second rating of the same interaction is
//! refused, races included (W4-COM-13).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, CharSpec, Errors, char_field};
use platform::time::now_micros;
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::CompaniesState;
use crate::staff::duplicate;

/// The interaction types (`CompanyFeedback.InteractionType`).
pub const TYPES: [&str; 4] = ["JOB", "TASK", "EVENT", "SESSION"];
/// The unique key on company, type, entity and author.
const KEY: &str = "company_feedback_company_id_interaction_t";
/// `comment`: the model column, kept as sent.
const COMMENT: CharSpec = CharSpec { max_length: Some(1000), allow_null: true, allow_blank: true, trim: false };

/// Python's `int(rating)`: whole numbers and their text, a float cut toward
/// zero, a boolean as 0 or 1; anything else is not a number.
///
/// ```
/// use companies::feedback::rating;
/// use serde_json::json;
/// assert_eq!(rating(&json!(4)), Some(4));
/// assert_eq!(rating(&json!(" 5 ")), Some(5));
/// assert_eq!(rating(&json!(4.7)), Some(4));
/// assert_eq!(rating(&json!(true)), Some(1));
/// assert_eq!(rating(&json!("4.5")), None);
/// assert_eq!(rating(&json!(null)), None);
/// ```
pub fn rating(v: &Value) -> Option<i64> {
    match v {
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)),
        Value::String(s) => platform::py::int(s).map(|n| i64::try_from(n).unwrap_or(i64::MAX)),
        _ => None,
    }
}

/// A refusal of the target check: its text and whether it is a 404.
type Refusal = (&'static str, bool);

async fn exists(conn: &mut MySqlConnection, sql: &str, a: &str, b: &str) -> sqlx::Result<bool> {
    let sql = format!("SELECT EXISTS ({sql})");
    let found: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(a).bind(b).fetch_one(conn).await?;
    Ok(found == 1)
}

/// The verified company of organisation `org` (the first by id).
async fn company_of_org(conn: &mut MySqlConnection, org: &str) -> sqlx::Result<Result<String, Refusal>> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM company WHERE org_id = ? AND status = 'verified' ORDER BY id LIMIT 1")
            .bind(org)
            .fetch_optional(conn)
            .await?;
    Ok(found.ok_or(("Company not found.", true)))
}

/// The company `user` may rate for `entity` of `kind`, or the refusal.
///
/// # Errors
/// A failed query.
pub async fn target(
    conn: &mut MySqlConnection,
    kind: &str,
    entity: &str,
    user: &str,
) -> sqlx::Result<Result<String, Refusal>> {
    match kind {
        "JOB" => {
            let company: Option<String> =
                sqlx::query_scalar("SELECT company_id FROM company_jobs WHERE id = ? AND is_deleted = 0")
                    .bind(entity)
                    .fetch_optional(&mut *conn)
                    .await?;
            let Some(company) = company else { return Ok(Err(("Job not found.", true))) };
            let sql = "SELECT 1 FROM user_job_application WHERE job_id = ? AND user_id = ? AND status IN ('Selected', 'Rejected')";
            if !exists(conn, sql, entity, user).await? {
                return Ok(Err((
                    "You can only give feedback after your application has reached a final outcome.",
                    false,
                )));
            }
            Ok(Ok(company))
        }
        "TASK" => {
            let company: Option<Option<String>> =
                sqlx::query_scalar("SELECT submitted_by_company_id FROM task_list WHERE id = ? AND is_deleted = 0")
                    .bind(entity)
                    .fetch_optional(&mut *conn)
                    .await?;
            let Some(company) = company.flatten() else { return Ok(Err(("Company task not found.", true))) };
            let sql = "SELECT 1 FROM karma_activity_log WHERE task_id = ? AND user_id = ? AND appraiser_approved = 1";
            if !exists(conn, sql, entity, user).await? {
                return Ok(Err(("You can only give feedback on a task you've completed and had approved.", false)));
            }
            Ok(Ok(company))
        }
        "EVENT" => {
            let org: Option<Option<String>> =
                sqlx::query_scalar("SELECT organiser_org_id FROM events WHERE id = ? AND organiser_type = 'company'")
                    .bind(entity)
                    .fetch_optional(&mut *conn)
                    .await?;
            let Some(org) = org.flatten().filter(|o| !o.is_empty()) else {
                return Ok(Err(("Company event not found.", true)));
            };
            let sql = "SELECT 1 FROM events_connection WHERE event_id = ? AND entity_id = ?
                          AND entity_type = 'user_ticket' AND ticket_status = 'active'";
            if !exists(conn, sql, entity, user).await? {
                return Ok(Err(("You can only give feedback on an event you attended.", false)));
            }
            company_of_org(conn, &org).await
        }
        "SESSION" => {
            let org: Option<Option<String>> = sqlx::query_scalar(
                "SELECT entity_id FROM mentorship_session WHERE id = ? AND session_type = 'COMPANY_SESSION'
                    AND status = 'COMPLETED'",
            )
            .bind(entity)
            .fetch_optional(&mut *conn)
            .await?;
            let Some(org) = org.flatten().filter(|o| !o.is_empty()) else {
                return Ok(Err(("Completed company mentorship session not found.", true)));
            };
            let sql = "SELECT 1 FROM mentorship_session_user_link WHERE session_id = ? AND user_id = ? AND participant_role = 'MENTEE'";
            if !exists(conn, sql, entity, user).await? {
                return Ok(Err(("You can only give feedback on a session you attended as a mentee.", false)));
            }
            company_of_org(conn, &org).await
        }
        _ => Ok(Err(("Invalid interaction_type.", false))),
    }
}

/// `POST feedback/`.
pub async fn submit(
    State(st): State<CompaniesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let kind = body.get("interaction_type").and_then(Value::as_str).filter(|k| TYPES.contains(k));
    let kind = kind.ok_or_else(|| ApiError::bad("Invalid interaction_type."))?;
    let entity = body.truthy("entity_id").map(platform::py::to_str);
    let entity = entity.ok_or_else(|| ApiError::bad("entity_id is required."))?;
    let stars = body.get("rating").and_then(rating);
    let stars = stars.ok_or_else(|| ApiError::bad("rating must be an integer between 1 and 5."))?;
    if !(1..=5).contains(&stars) {
        return Err(ApiError::bad("rating must be between 1 and 5."));
    }
    let comment = match body.get("comment") {
        None => None,
        Some(v) => char_field(v, &COMMENT).map_err(|m| {
            let mut e = Errors::default();
            e.add("comment", m);
            e.into_message_error()
        })?,
    };
    let mut conn = st.core.pool.acquire().await?;
    let company = match target(&mut conn, kind, &entity, user.id()).await? {
        Ok(company) => company,
        Err((text, true)) => return Err(ApiError::coded(404, text)),
        Err((text, false)) => return Err(ApiError::bad(text)),
    };
    let done = sqlx::query(
        "INSERT INTO company_feedback (id, company_id, interaction_type, entity_id, submitted_by, rating, comment, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&company)
    .bind(kind)
    .bind(&entity)
    .bind(user.id())
    .bind(stars)
    .bind(comment)
    .bind(now_micros())
    .execute(&mut *conn)
    .await;
    match done {
        Err(e) if duplicate(&e, KEY) => Err(ApiError::bad("You have already submitted feedback for this interaction.")),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(ok_message("Feedback submitted successfully.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ratings_read_as_python_int() {
        assert_eq!(rating(&json!(-2)), Some(-2));
        assert_eq!(rating(&json!("x")), None);
        assert_eq!(rating(&json!([5])), None);
        assert_eq!(rating(&json!(false)), Some(0));
    }

    #[test]
    fn comments_are_capped() {
        assert!(char_field(&json!("x".repeat(1000)), &COMMENT).is_ok());
        assert!(char_field(&json!("x".repeat(1001)), &COMMENT).is_err());
        assert_eq!(TYPES.len(), 4);
    }
}
