//! The mentor's own profile: `profile/` GET and PATCH and
//! `profile/completion/` (Django `MentorProfileAPI`, mentor_views.py:362-461;
//! `MentorProfileCompletionAPI`, analytics_views.py:91-140), with the feed
//! in [`activity`], the numbers in [`analytics`] and the public pages in
//! [`public`].
//!
//! The profile's rating comes from the roster's grouped rating query
//! instead of four queries of its own.

pub mod activity;
pub mod analytics;
pub mod public;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::form::Sent;
use crate::profiles::{self, Audience, MentorRow};
use crate::{MentorsState, access, form, igs};

/// `user_id`'s LinkedIn link.
async fn linkedin(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<String>> {
    let found: Option<Option<String>> =
        sqlx::query_scalar("SELECT linkedin FROM socials WHERE user_id = ? ORDER BY id LIMIT 1")
            .bind(user_id)
            .fetch_optional(conn)
            .await?;
    Ok(found.flatten())
}

/// The profile shape with LinkedIn added.
async fn shown(conn: &mut MySqlConnection, m: &MentorRow) -> sqlx::Result<Value> {
    let mut data =
        profiles::details(&mut *conn, std::slice::from_ref(m), Audience::Full).await?.pop().unwrap_or_default();
    data["linkedin"] = json!(linkedin(conn, &m.user_id).await?);
    Ok(data)
}

/// GET `profile/`: the caller's profile, every application, LinkedIn and
/// the saved groups of all applications with their status.
///
/// # Errors
/// 403 without the Mentor role, 404 without a profile, or a failed query.
pub async fn get(State(st): State<MentorsState>, user: AuthUser) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let Some(m) = profiles::by_user(&mut conn, user.id()).await? else {
        return Err(ApiError::coded(404, "No approved mentor profiles found."));
    };
    let mut data = shown(&mut conn, &m).await?;
    let saved: Vec<String> = data["applications"]
        .as_array()
        .map(|apps| apps.iter().flat_map(|a| igs::stored(a.get("preferred_ig_ids"))).collect())
        .unwrap_or_default();
    let ids = crate::model::distinct_ids(saved);
    let groups: Vec<(String, String)> = if ids.is_empty() {
        Vec::new()
    } else {
        platform::sql::fetch_in(
            &mut *conn,
            "SELECT id, status FROM interest_group WHERE id IN ({ids}) ORDER BY id",
            &[],
            &ids,
        )
        .await?
    };
    data["preferred_igs"] =
        Value::Array(groups.into_iter().map(|(id, status)| json!({"id": id, "status": status})).collect());
    Ok(ok_with(&Message::general("Successfully retrieved mentor profile."), &data))
}

/// The `hours` choice of the profile form, which also takes `""`.
fn hours(value: Option<&Value>) -> Result<Option<String>, String> {
    match value {
        Some(Value::String(s)) if s.is_empty() => Ok(Some(String::new())),
        other => form::hours(other),
    }
}

/// A sent text field (null included), or [`Sent::Absent`] when the key is
/// missing or its value is refused (the refusal goes into `e`).
fn sent(body: &Body, e: &mut Errors, key: &str, max: Option<usize>) -> Sent<String> {
    if body.get(key).is_none() {
        return Sent::Absent;
    }
    let spec = CharSpec { max_length: max, allow_null: true, allow_blank: true, trim: true };
    let checked = body.char(key, &spec, false).and_then(|v| {
        if let Some(s) = v.as_deref().filter(|s| !s.is_empty()) {
            form::safe_text(s)?;
            if max.is_none() && s.chars().count() > 5000 {
                return Err("Value exceeds maximum allowed length of 5000 characters.".into());
            }
        }
        Ok(v)
    });
    checked.map_or_else(
        |m| {
            e.add(key, m);
            Sent::Absent
        },
        Sent::Value,
    )
}

/// PATCH `profile/`: about, expertise, hours and LinkedIn.
///
/// # Errors
/// 403, 404, Django's 400s, or a failed query.
pub async fn update(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM user_mentor WHERE user_id = ? ORDER BY created_at, id LIMIT 1 FOR UPDATE")
            .bind(me)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(id) = found else { return Err(ApiError::coded(404, crate::model::NO_PROFILE)) };
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let mut e = Errors::default();
    let about = sent(&body, &mut e, "about", Some(1000));
    let expertise = sent(&body, &mut e, "expertise", None);
    let hours = body.get("hours").and_then(|_| hours(body.get("hours")).map_err(|m| e.add("hours", m)).ok());
    let link = body.get("linkedin").and_then(|_| {
        let spec = CharSpec { max_length: None, allow_null: false, allow_blank: true, trim: true };
        let v = body.char("linkedin", &spec, false).and_then(|l| l.map(|v| form::linkedin(&v).map(|()| v)).transpose());
        v.map_err(|m| e.add("linkedin", m)).ok()
    });
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    if let Some(l) = &link {
        crate::links::set_linkedin(&mut tx, me, l.as_deref().filter(|v| !v.is_empty())).await?;
    }
    sqlx::query(
        "UPDATE user_mentor SET about = IF(?, ?, about), expertise = IF(?, ?, expertise), hours = IF(?, ?, hours), \
         updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(about.is_sent())
    .bind(about.get().map(String::as_str))
    .bind(expertise.is_sent())
    .bind(expertise.get().map(String::as_str))
    .bind(hours.is_some())
    .bind(hours.clone().flatten())
    .bind(me)
    .bind(now_micros())
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut conn = st.core.pool.acquire().await?;
    let m = profiles::by_id(&mut conn, &id).await?.ok_or_else(|| ApiError::coded(404, crate::model::NO_PROFILE))?;
    Ok(ok_with(&Message::general("Mentor profile updated successfully."), &shown(&mut conn, &m).await?))
}

/// GET `profile/completion/`: the share of the checklist done (about,
/// expertise, LinkedIn, and the groups for an approved IG mentor).
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn completion(State(st): State<MentorsState>, user: AuthUser) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let me = user.id();
    let profile: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT about, expertise FROM user_mentor WHERE user_id = ? ORDER BY created_at, id LIMIT 1")
            .bind(me)
            .fetch_optional(&mut *conn)
            .await?;
    let filled = |v: Option<&String>| v.is_some_and(|s| !s.is_empty());
    let (about, expertise) = profile.unwrap_or_default();
    let link = linkedin(&mut conn, me).await?;
    let ig_app: Option<(Option<platform::json_text::JsonText>,)> = sqlx::query_as(
        "SELECT CAST(preferred_ig_ids AS CHAR) FROM mentor_application WHERE user_id = ? AND mentor_tier = 'IG_MENTOR' \
         AND status = 'APPROVED' ORDER BY id LIMIT 1",
    )
    .bind(me)
    .fetch_optional(&mut *conn)
    .await?;
    let groups = ig_app.map(|(ids,)| ids.is_some_and(|j| platform::py::truthy(&j.0)));
    let checks = [Some(filled(about.as_ref())), Some(filled(expertise.as_ref())), Some(filled(link.as_ref())), groups];
    let applicable: Vec<bool> = checks.iter().flatten().copied().collect();
    let done = applicable.iter().filter(|v| **v).count();
    let percentage = if applicable.is_empty() { 0 } else { percent(done, applicable.len()) };
    Ok(ok(&json!({
        "percentage": percentage,
        "checklist": {
            "about": checks[0],
            "expertise": checks[1],
            "linkedin": checks[2],
            "preferred_igs": groups,
        },
    })))
}

/// Python's `round(done / of * 100)` (halves to even).
///
/// ```
/// assert_eq!(mentors::profile::percent(1, 3), 33);
/// assert_eq!(mentors::profile::percent(2, 3), 67);
/// assert_eq!(mentors::profile::percent(1, 8), 12);
/// assert_eq!(mentors::profile::percent(3, 8), 38);
/// ```
pub fn percent(done: usize, of: usize) -> i64 {
    let exact = done as f64 / of as f64 * 100.0;
    exact.round_ties_even() as i64
}
