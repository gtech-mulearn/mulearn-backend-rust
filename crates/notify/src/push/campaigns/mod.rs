//! `GET`/`POST push/admin/campaigns/` and
//! `POST push/admin/campaigns/{id}/{action}/`: the team's push campaigns.
//!
//! A campaign is saved as a draft, or as scheduled when it has a time; the
//! Python beat task starts a scheduled one. **Sending** (`{id}/send/`)
//! needs the Celery queue and FCM, so it stays on Django until wave 5: the
//! proxy sends that path to Django. Rust serves `cancel`.

pub mod audience;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::{Duration, NaiveDateTime};
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::dateparse::fromisoformat;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::Body;
use platform::py;
use platform::time::{drf_aware, drf_datetime, now_micros, py_isoformat_offset};
use serde_json::{Map, Value, json};

use self::audience::Audience;
use crate::NotifyState;
use crate::team::audit::{Spec, record};
use crate::team::require;

/// The table campaigns are logged under.
const ENTITY: &str = "push_campaign";
/// The list shows the newest this many.
const LIST_MAX: i64 = 100;

#[derive(sqlx::FromRow)]
struct CampaignRow {
    id: String,
    title: String,
    body: String,
    route: Option<String>,
    audience: String,
    status: String,
    scheduled_at: Option<NaiveDateTime>,
    respect_quiet_hours: bool,
    target_count: i32,
    sent_count: i32,
    skipped_count: i32,
    failed_count: i32,
    created_at: NaiveDateTime,
    sent_at: Option<NaiveDateTime>,
    created_by_name: Option<String>,
}

impl CampaignRow {
    /// `_campaign_dict` of a stored row (times in UTC).
    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "title": self.title, "body": self.body, "route": self.route,
            "audience": serde_json::from_str::<Value>(&self.audience).unwrap_or(Value::Null),
            "status": self.status, "scheduled_at": self.scheduled_at.map(drf_datetime),
            "respect_quiet_hours": self.respect_quiet_hours, "target_count": self.target_count,
            "sent_count": self.sent_count, "skipped_count": self.skipped_count, "failed_count": self.failed_count,
            "created_at": drf_datetime(self.created_at), "sent_at": self.sent_at.map(drf_datetime),
            "created_by": self.created_by_name,
        })
    }
}

/// `GET push/admin/campaigns/`: the newest [`LIST_MAX`] campaigns.
///
/// # Errors
/// No access, or the database fails.
pub async fn list(State(st): State<NotifyState>, user: AuthUser) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let rows: Vec<CampaignRow> = sqlx::query_as(
        "SELECT c.id, c.title, c.body, c.route, CAST(c.audience AS CHAR) AS audience, c.status, c.scheduled_at, \
         c.respect_quiet_hours, c.target_count, c.sent_count, c.skipped_count, c.failed_count, c.created_at, \
         c.sent_at, u.full_name AS created_by_name FROM push_campaign c LEFT JOIN `user` u ON u.id = c.created_by \
         ORDER BY c.created_at DESC, c.id DESC LIMIT ?",
    )
    .bind(LIST_MAX)
    .fetch_all(&st.core.pool)
    .await?;
    let campaigns: Vec<Value> = rows.iter().map(CampaignRow::to_json).collect();
    Ok(ok(&json!({"campaigns": campaigns})))
}

/// A campaign to save, checked.
#[derive(Debug)]
pub struct Draft {
    /// 1 to 100 characters.
    pub title: String,
    /// 1 to 240 characters.
    pub body: String,
    /// An app path, or none.
    pub route: Option<String>,
    /// Who it reaches.
    pub audience: Audience,
    /// The wall time and offset it was scheduled with.
    pub scheduled: Option<(NaiveDateTime, i64)>,
    /// Hold pushes during each person's quiet hours.
    pub respect_quiet_hours: bool,
}

/// `_route_ok`: no route, or an app path of at most 255 characters.
pub fn route_ok(route: Option<&str>) -> bool {
    route.is_none_or(|r| r.starts_with('/') && r.chars().count() <= 255)
}

/// Text of a body field, stripped; `Err` for a value that is not text and
/// not empty (Django answered 500 on those, W2-NTF-10).
fn text(body: &Body, key: &str) -> Result<String, ()> {
    match body.get(key) {
        Some(Value::String(s)) => Ok(py::strip(s).to_owned()),
        Some(v) if py::truthy(v) => Err(()),
        _ => Ok(String::new()),
    }
}

/// Django's checks of a new campaign, in its order. `respect_quiet_hours`
/// must be a JSON boolean: the text `"false"` meant true (W2-NTF-11).
///
/// # Errors
/// The first bad value's message.
pub fn draft(body: &Body, now: NaiveDateTime) -> Result<Draft, String> {
    let title = text(body, "title").ok().filter(|t| (1..=100).contains(&t.chars().count()));
    let title = title.ok_or("Title is required (up to 100 characters).")?;
    let message = text(body, "body").ok().filter(|t| (1..=240).contains(&t.chars().count()));
    let message = message.ok_or("Message is required (up to 240 characters).")?;
    let route = text(body, "route").map(|r| (!r.is_empty()).then_some(r));
    let route =
        route.ok().filter(|r| route_ok(r.as_deref())).ok_or("Link must be an app path like /events or /tasks.")?;
    let all = json!({"type": "all"});
    let audience = audience::validate(body.get("audience").filter(|a| py::truthy(a)).unwrap_or(&all))?;
    let scheduled = match body.get("scheduled_at").filter(|v| py::truthy(v)) {
        None => None,
        Some(v) => Some(schedule(&py::to_str(v), now)?),
    };
    let respect_quiet_hours = match body.get("respect_quiet_hours") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("respect_quiet_hours must be true or false.".into()),
    };
    Ok(Draft { title, body: message, route, audience, scheduled, respect_quiet_hours })
}

/// `scheduled_at`: an ISO time with a zone, at most a minute ago.
fn schedule(text: &str, now: NaiveDateTime) -> Result<(NaiveDateTime, i64), String> {
    let (local, offset) =
        fromisoformat(&text.replace('Z', "+00:00")).ok_or("scheduled_at must be an ISO date-time.")?;
    let offset = offset.ok_or("scheduled_at must include a time zone.")?;
    let utc = local - Duration::microseconds(offset);
    if utc < now - Duration::minutes(1) {
        return Err("scheduled_at is in the past.".into());
    }
    Ok((local, offset))
}

/// `POST push/admin/campaigns/`: saves a draft or scheduled campaign and
/// answers with it (its time as sent, with the sender's offset).
///
/// # Errors
/// No access, a bad value, or the database fails.
pub async fn create(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let now = now_micros();
    let d = draft(&body, now).map_err(ApiError::bad)?;
    let roles = st.core.permissions.roles(user.id()).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let status = if d.scheduled.is_some() { "scheduled" } else { "draft" };
    let utc = d.scheduled.map(|(local, off)| local - Duration::microseconds(off));
    let mut tx = st.core.pool.begin().await?;
    let target = audience::count(&mut tx, &d.audience).await?;
    sqlx::query(
        "INSERT INTO push_campaign (id, title, body, route, audience, status, scheduled_at, respect_quiet_hours, \
         target_count, sent_count, skipped_count, failed_count, created_by, created_at, updated_at, sent_at) \
         VALUES (?, ?, ?, ?, CAST(? AS JSON), ?, ?, ?, ?, 0, 0, 0, ?, ?, ?, NULL)",
    )
    .bind(&id)
    .bind(&d.title)
    .bind(&d.body)
    .bind(&d.route)
    .bind(d.audience.to_json().to_string())
    .bind(status)
    .bind(utc)
    .bind(d.respect_quiet_hours)
    .bind(target)
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let mut logged = Map::new();
    logged.insert("title".into(), json!(d.title));
    logged.insert("body".into(), json!(d.body));
    logged.insert("route".into(), json!(d.route));
    logged.insert("audience".into(), d.audience.to_json());
    logged.insert("scheduled_at".into(), json!(d.scheduled.map(|(t, o)| py_isoformat_offset(t, o))));
    logged.insert("respect_quiet_hours".into(), json!(d.respect_quiet_hours));
    let spec = Spec {
        action: Action::PushCampaignCreate,
        actor_id: user.id(),
        roles: &roles,
        new_data: Some(logged),
        old_data: None,
        audience_size: Some(target),
        audience_label: None,
        title: Some(&d.title),
    };
    record(&mut tx, spec, ENTITY, &id).await?;
    let name: Option<Option<String>> = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(user.id())
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    let campaign = json!({
        "id": id, "title": d.title, "body": d.body, "route": d.route, "audience": d.audience.to_json(),
        "status": status, "scheduled_at": d.scheduled.map(|(t, o)| drf_aware(t, o)),
        "respect_quiet_hours": d.respect_quiet_hours, "target_count": target, "sent_count": 0,
        "skipped_count": 0, "failed_count": 0, "created_at": drf_datetime(now), "sent_at": null,
        "created_by": name.flatten(),
    });
    Ok(ok_with(&Message::general("Campaign saved."), &campaign))
}

/// `POST push/admin/campaigns/{id}/{action}/`: `cancel` stops a draft,
/// scheduled or sending campaign.
///
/// # Errors
/// No access, an unknown campaign or action (404 with statusCode 400, as
/// Django), a finished campaign, or the database fails.
pub async fn action(
    State(st): State<NotifyState>,
    user: AuthUser,
    Path((campaign_id, action)): Path<(String, String)>,
) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, i32, String)> =
        sqlx::query_as("SELECT status, target_count, title FROM push_campaign WHERE id = ? FOR UPDATE")
            .bind(&campaign_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((status, target, title)) = found else { return Err(ApiError::Missing("Campaign not found.".into())) };
    match action.as_str() {
        "cancel" => {}
        "send" => {
            tracing::error!(campaign = %campaign_id, "campaign send reached Rust: the proxy must send it to Django");
            return Err(ApiError::bad("Sending is not available on this server yet. Try again in a minute."));
        }
        _ => return Err(ApiError::Missing("Unknown action.".into())),
    }
    if !matches!(status.as_str(), "draft" | "scheduled" | "sending") {
        return Err(ApiError::bad(format!("This campaign is already {status}.")));
    }
    sqlx::query("UPDATE push_campaign SET status = 'cancelled' WHERE id = ?")
        .bind(&campaign_id)
        .execute(&mut *tx)
        .await?;
    let roles = st.core.permissions.roles(user.id()).await?;
    let spec = Spec {
        action: Action::PushCampaignCancel,
        actor_id: user.id(),
        roles: &roles,
        new_data: None,
        old_data: None,
        audience_size: Some(i64::from(target)),
        audience_label: None,
        title: Some(&title),
    };
    record(&mut tx, spec, ENTITY, &campaign_id).await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Campaign cancelled."), &json!({"status": "cancelled"})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(body: Value) -> Result<Draft, String> {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_opt(12, 0, 0).unwrap();
        let Value::Object(map) = body else { unreachable!("tests pass objects") };
        draft(&Body::from_json(map), now)
    }

    #[test]
    fn drafts_are_checked_in_djangos_order() {
        let d = run(json!({"title": " Hi ", "body": "There", "route": " ", "audience": {},
                           "scheduled_at": "2026-12-20T18:00+05:30"}))
        .unwrap();
        assert_eq!((d.title.as_str(), d.route, d.audience.kind.as_str()), ("Hi", None, "all"));
        assert_eq!(d.scheduled.map(|(t, o)| drf_aware(t, o)).as_deref(), Some("2026-12-20T18:00:00+05:30"));
        assert!(d.respect_quiet_hours);
        let ok = json!({"title": "t", "body": "b"});
        let with = |k: &str, v: Value| {
            let mut b = ok.clone();
            b[k] = v;
            b
        };
        for (body, message) in [
            (json!({"body": "b"}), "Title is required (up to 100 characters)."),
            (with("title", json!(5)), "Title is required (up to 100 characters)."),
            (with("title", json!("x".repeat(101))), "Title is required (up to 100 characters)."),
            (with("body", json!(" ")), "Message is required (up to 240 characters)."),
            (with("route", json!("events")), "Link must be an app path like /events or /tasks."),
            (with("route", json!(format!("/{}", "a".repeat(255)))), "Link must be an app path like /events or /tasks."),
            (with("audience", json!("all")), "audience must be an object"),
            (with("scheduled_at", json!("tomorrow")), "scheduled_at must be an ISO date-time."),
            (with("scheduled_at", json!("2026-12-21T10:00")), "scheduled_at must include a time zone."),
            (with("scheduled_at", json!("2026-12-20T11:58Z")), "scheduled_at is in the past."),
            (with("respect_quiet_hours", json!("false")), "respect_quiet_hours must be true or false."),
        ] {
            assert_eq!(run(body.clone()).unwrap_err(), message, "{body}");
        }
        assert!(run(with("scheduled_at", json!("2026-12-20T11:59:30Z"))).is_ok());
        assert!(!run(with("respect_quiet_hours", json!(false))).unwrap().respect_quiet_hours);
    }
}
