//! `POST notification/admin/broadcast/`: an announcement to everyone.
//!
//! It is one `ADMIN_BROADCAST` row with target `global` and category
//! `ADMIN`, logged with the audience size (every active user but the
//! sender). Django wrote one personal row per user instead when fewer than
//! 500 users were active (`NOTIFICATION_BROADCAST_THRESHOLD`), which only a
//! local copy of the database ever has; here it is always the one row.
//!
//! Changes from Django, owner decisions:
//! - `redirect_url` is at most 100 characters, the column's width; Django
//!   allowed 255 and answered 500 from 101 (W2-NTF-3). It must pass the
//!   link rule (W2-NTF-24).
//! - The same title and body from the same sender within
//!   [`DUPLICATE_SECS`] is refused, so a double click sends once (W2-NTF-19).
//! - One sender sends at most [`DAILY_LIMIT`] in 24 hours (W2-NTF-26).
//!   Both checks read the activity log under a lock on the sender, so
//!   deleting an announcement does not reset them.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::{Duration, NaiveDateTime};
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::db::lock_user;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, CharSpec, Errors, NULL, integer_field};
use platform::time::now_micros;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::audit::{ENTITY, Spec, record};
use super::fields::{DESCRIPTION, TITLE, link};
use super::require;
use super::write::new_id;
use crate::NotifyState;
use crate::body::parse as parse_body;
use crate::ids::NotifId;

/// Seconds in which an identical send is refused (W2-NTF-19).
pub const DUPLICATE_SECS: i64 = 60;
/// Sends to everyone one sender may make in 24 hours (W2-NTF-26).
pub const DAILY_LIMIT: usize = 5;
/// `expires_in_days` when it is not given.
pub const DEFAULT_DAYS: i64 = 7;

/// `redirect_url`: nullable, not blank, at most the column's 100.
const REDIRECT_URL: CharSpec = CharSpec { max_length: Some(100), allow_null: true, allow_blank: false, trim: true };

/// A validated send.
struct Form {
    title: String,
    description: String,
    redirect_url: Option<String>,
    days: i64,
}

/// Django's `AdminBroadcastDispatchSerializer`, with the link rule.
fn form(body: &Body) -> Result<Form, Errors> {
    let mut errors = Errors::default();
    let mut text =
        |key: &str, spec: &CharSpec| body.char(key, spec, true).map_err(|e| errors.add(key, e)).ok().flatten();
    let title = text("title", &TITLE);
    let description = text("description", &DESCRIPTION);
    let redirect_url = link(&mut errors, "redirect_url", body.char("redirect_url", &REDIRECT_URL, false));
    let days = match body.get("expires_in_days") {
        None => Some(DEFAULT_DAYS),
        Some(Value::Null) => {
            errors.add("expires_in_days", NULL);
            None
        }
        Some(v) => integer_field(v, Some(1), Some(90)).map_err(|e| errors.add("expires_in_days", e)).ok(),
    };
    match (title, description, days) {
        (Some(title), Some(description), Some(days)) if errors.is_empty() => {
            Ok(Form { title, description, redirect_url, days })
        }
        _ => Err(errors),
    }
}

/// Refuses a repeat within [`DUPLICATE_SECS`] and a send past
/// [`DAILY_LIMIT`], from the sender's logged sends of the last day.
async fn check_limits(conn: &mut MySqlConnection, sender: &str, f: &Form, now: NaiveDateTime) -> Result<(), ApiError> {
    let sent: Vec<(Option<String>, Option<String>, NaiveDateTime)> = sqlx::query_as(
        "SELECT JSON_UNQUOTE(JSON_EXTRACT(new_data, '$.title')), JSON_UNQUOTE(JSON_EXTRACT(new_data, '$.description')), \
         created_at FROM system_action_log \
         WHERE actor_user_id = ? AND action_type = 'NOTIF_BROADCAST_SEND' AND created_at > ?",
    )
    .bind(sender)
    .bind(now - Duration::days(1))
    .fetch_all(conn)
    .await?;
    let recent = now - Duration::seconds(DUPLICATE_SECS);
    let repeat = sent.iter().any(|(title, description, at)| {
        *at > recent
            && title.as_deref() == Some(f.title.as_str())
            && description.as_deref() == Some(f.description.as_str())
    });
    if repeat {
        return Err(ApiError::bad("This announcement was sent a moment ago"));
    }
    if sent.len() >= DAILY_LIMIT {
        return Err(ApiError::bad(format!("You can send at most {DAILY_LIMIT} announcements to everyone in 24 hours")));
    }
    Ok(())
}

/// `POST notification/admin/broadcast/`.
pub async fn send(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let body = parse_body(&headers, &bytes)?;
    let f = form(&body).map_err(Errors::into_general_error)?;
    let roles = st.core.permissions.roles(user.id()).await?;
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, user.id()).await? {
        return Err(ApiError::bad("User not found"));
    }
    let now = now_micros();
    check_limits(&mut tx, user.id(), &f, now).await?;
    let active: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM `user` WHERE suspended_at IS NULL AND suspended_by IS NULL")
            .fetch_one(&mut *tx)
            .await?;
    let id = new_id();
    sqlx::query(
        "INSERT INTO broadcast_notification (id, title, description, url, target_type, target_id, created_by, \
         created_at, expires_at, notif_type, category, context, actor_id) \
         VALUES (?, ?, ?, ?, 'global', NULL, ?, ?, ?, 'ADMIN_BROADCAST', 'ADMIN', CAST(? AS JSON), ?)",
    )
    .bind(&id)
    .bind(&f.title)
    .bind(&f.description)
    .bind(&f.redirect_url)
    .bind(user.id())
    .bind(now)
    .bind(now + Duration::days(f.days))
    .bind(json!({"title": f.title, "body": f.description}).to_string())
    .bind(user.id())
    .execute(&mut *tx)
    .await?;
    let mut new_data = Map::new();
    new_data.insert("title".into(), json!(f.title));
    new_data.insert("description".into(), json!(f.description));
    new_data.insert("redirect_url".into(), json!(f.redirect_url));
    new_data.insert("expires_in_days".into(), json!(f.days));
    let spec = Spec {
        action: Action::NotifBroadcastSend,
        actor_id: user.id(),
        roles: &roles,
        new_data: Some(new_data),
        old_data: None,
        // Django's count leaves the sender out.
        audience_size: Some((active - 1).max(0)),
        audience_label: Some("Everyone"),
        title: Some(&f.title),
    };
    record(&mut tx, spec, ENTITY, &NotifId::shown(&id)).await?;
    tx.commit().await?;
    Ok(ok_message("Broadcast dispatched successfully."))
}
