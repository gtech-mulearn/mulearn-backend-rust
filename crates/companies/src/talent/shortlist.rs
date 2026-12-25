//! `mulearners/shortlist/` GET and POST, `mulearners/shortlist/{user_id}/`
//! DELETE. Django routed every method to both paths; the three pairs that
//! always failed answer 405 (W4-COM-1).
//!
//! The list is unpaginated as in Django, newest first, at most [`MAX_ROWS`]
//! rows (W4-COM-33), and drops learners whose profile went private. A
//! `note` holds at most 500 characters (W4-COM-19). A learner already on the
//! list is refused even when two requests race (W4-COM-13).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::{Body, CharSpec, Errors, char_field};
use platform::time::{now_micros, whole_second};
use serde_json::{Value, json};

use super::{Learner, PUBLIC, colleges, columns, joins, row};
use crate::CompaniesState;
use crate::staff::{NO_PROFILE, acting, duplicate};

/// Most rows the list answers.
pub const MAX_ROWS: u32 = crate::staff::MAX_ROWS;
/// The unique key on company and learner.
const KEY: &str = "company_talent_shortlist_company_id_user_id";
/// `note`: Django's model column, kept as sent.
const NOTE: CharSpec = CharSpec { max_length: Some(500), allow_null: true, allow_blank: true, trim: false };

#[derive(sqlx::FromRow)]
struct Listed {
    #[sqlx(flatten)]
    learner: Learner,
    note: Option<String>,
}

fn refused() -> ApiError {
    ApiError::coded(403, NO_PROFILE)
}

/// `GET mulearners/shortlist/`.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let a = acting(&st.core.pool, user.id(), raw.as_deref(), refused()).await?;
    let sql = format!(
        "SELECT {}, s.note FROM company_talent_shortlist s JOIN `user` u ON u.id = s.user_id {}
          WHERE s.company_id = ? AND {PUBLIC} ORDER BY s.created_at DESC, s.id LIMIT {MAX_ROWS}",
        columns!(),
        joins!()
    );
    let mut conn = st.core.pool.acquire().await?;
    let rows: Vec<Listed> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&a.company.id).fetch_all(&mut *conn).await?;
    let ids: Vec<&str> = rows.iter().map(|r| r.learner.id.as_str()).collect();
    let all = colleges(&mut conn, &ids).await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut v = row(&r.learner, &all);
            v["shortlist_note"] = json!(r.note);
            v
        })
        .collect();
    Ok(ok(&json!({"data": data})))
}

/// The learner a body names: text or a number, as Django's lookup took it.
fn candidate(body: &Body) -> Option<String> {
    match body.get("user_id")? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `POST mulearners/shortlist/`.
pub async fn add(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let a = acting(&st.core.pool, user.id(), raw.as_deref(), refused()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let found: Option<String> = match candidate(&body) {
        None => None,
        Some(id) => {
            let sql = format!("SELECT u.id FROM `user` u WHERE u.id = ? AND {} AND {PUBLIC}", platform::db::ACTIVE);
            sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut *conn).await?
        }
    };
    let learner = found.ok_or_else(|| ApiError::coded(404, "User not found."))?;
    let note = match body.get("note") {
        None => None,
        Some(v) => char_field(v, &NOTE).map_err(|m| {
            let mut e = Errors::default();
            e.add("note", m);
            e.into_message_error()
        })?,
    };
    let done = sqlx::query(
        "INSERT INTO company_talent_shortlist (id, company_id, user_id, note, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&a.company.id)
    .bind(&learner)
    .bind(note)
    .bind(user.id())
    // Django's `get_current_utc_time()`: whole seconds, so picks of one
    // second tie and the id orders them.
    .bind(whole_second(now_micros()))
    .execute(&mut *conn)
    .await;
    match done {
        Err(e) if duplicate(&e, KEY) => Err(ApiError::bad("This learner is already on your shortlist.")),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(ok_message("Learner added to shortlist successfully.")),
    }
}

/// `DELETE mulearners/shortlist/{user_id}/`.
pub async fn remove(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(learner): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let a = acting(&st.core.pool, user.id(), raw.as_deref(), refused()).await?;
    let gone = sqlx::query("DELETE FROM company_talent_shortlist WHERE company_id = ? AND user_id = ?")
        .bind(&a.company.id)
        .bind(&learner)
        .execute(&st.core.pool)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::coded(404, "Shortlist entry not found."));
    }
    Ok(ok_message("Learner removed from shortlist successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_candidate_is_text_or_a_number() {
        let body = |v: Value| Body::from_json(v.as_object().cloned().unwrap_or_default());
        assert_eq!(candidate(&body(json!({"user_id": "u-1"}))).as_deref(), Some("u-1"));
        assert_eq!(candidate(&body(json!({"user_id": 7}))).as_deref(), Some("7"));
        assert_eq!(candidate(&body(json!({"user_id": ""}))), None);
        assert_eq!(candidate(&body(json!({"user_id": ["u"]}))), None);
        assert_eq!(candidate(&body(json!({}))), None);
    }

    #[test]
    fn notes_keep_their_text_up_to_500() {
        assert_eq!(char_field(&json!(" hi "), &NOTE), Ok(Some(" hi ".into())));
        assert_eq!(char_field(&json!(null), &NOTE), Ok(None));
        assert!(char_field(&json!("x".repeat(501)), &NOTE).is_err());
        assert!(KEY.starts_with("company_talent_shortlist"));
    }
}
