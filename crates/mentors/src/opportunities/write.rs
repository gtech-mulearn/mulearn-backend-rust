//! The opportunity writes (Django `IgOpportunityListCreateAPI.post`,
//! `IgOpportunityDetailAPI.patch` and `.delete`, `IgOpportunityPublishAPI`,
//! `IgOpportunityCloseAPI`; `IgOpportunityCreateSerializer` and
//! `IgOpportunityUpdateSerializer`).
//!
//! - Create needs an active mentor profile, then authority: an IG grant for
//!   `ig`, a company or campus grant for `org`, both when both are sent. A
//!   new opportunity is a DRAFT; create and publish write `OPPORTUNITY_POST`.
//! - Bodies are strict ("Unknown field.", the project's serializers).
//!   `application_url` is an `http(s)` link and the start comes before the
//!   end (W4-MEN-23).
//! - Each change locks the row; publish takes a DRAFT, close a PUBLISHED
//!   one, and the archive (DELETE) needs no active profile, as on Django.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, Errors, primary_key_field};
use platform::py;
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::form::{CREATE_KEYS, NO_TARGET, START_BEFORE_END, UPDATE_KEYS, fields, in_order, kind};
use super::{Row, SELECT, own};
use crate::model::Tier;
use crate::sessions::form::{general, keep};
use crate::{MentorsState, access, scopes};

/// Create without the grant the target needs.
pub const NO_GRANT: &str = "You do not hold an active mentor grant for that IG/org.";

/// Django's refusal for a deactivated mentor, per action (`post`, `edit`,
/// `publish`, `close`).
///
/// ```
/// assert_eq!(
///     mentors::opportunities::write::inactive_text("post"),
///     "Your mentor account is deactivated and cannot post opportunities."
/// );
/// ```
pub fn inactive_text(verb: &str) -> String {
    format!("Your mentor account is deactivated and cannot {verb} opportunities.")
}

async fn require_active(conn: &mut MySqlConnection, user_id: &str, verb: &str) -> ApiResult<()> {
    if scopes::profile_active(conn, user_id).await? { Ok(()) } else { Err(ApiError::coded(403, inactive_text(verb))) }
}

/// Whether `user_id` may create for the raw `ig` and `org` values.
async fn authorised(
    conn: &mut MySqlConnection,
    user_id: &str,
    ig: Option<&Value>,
    org: Option<&Value>,
) -> sqlx::Result<bool> {
    let id = |v: Option<&Value>| v.filter(|v| py::truthy(v)).map(py::to_str);
    let (ig, org) = (id(ig), id(org));
    let on_ig = match &ig {
        Some(g) => scopes::holds(&mut *conn, user_id, Tier::Ig, Some(g)).await?,
        None => false,
    };
    let on_org = match &org {
        Some(o) => {
            scopes::holds(&mut *conn, user_id, Tier::Company, Some(o)).await?
                || scopes::holds(&mut *conn, user_id, Tier::Campus, Some(o)).await?
        }
        None => false,
    };
    Ok(if ig.is_some() && org.is_some() { on_ig && on_org } else { on_ig || on_org })
}

/// A related key: not sent is `None`.
async fn pk(
    conn: &mut MySqlConnection,
    table: &str,
    v: Option<&Value>,
) -> sqlx::Result<Result<Option<String>, String>> {
    match v {
        None => Ok(Ok(None)),
        Some(v) => primary_key_field(conn, table, v, true).await,
    }
}

async fn by_id(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Row> {
    let sql = format!("{SELECT} WHERE o.id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(conn).await
}

async fn log(conn: &mut MySqlConnection, user_id: &str, id: &str, new_data: Value) -> sqlx::Result<String> {
    let entry = Entry {
        action: Action::OpportunityPost,
        actor_id: user_id,
        subject_id: None,
        ig_id: None,
        entity_name: "ig_opportunity",
        entity_id: id,
        old_data: None,
        new_data: Some(new_data),
        remarks: None,
    };
    audit::record(conn, entry).await
}

/// POST `opportunities/`.
///
/// # Errors
/// 403 without the Mentor role, Django's coded 403s, field errors, or a
/// failed query.
pub async fn create(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    require_active(&mut tx, me, "post").await?;
    if !authorised(&mut tx, me, body.get("ig"), body.get("org")).await? {
        return Err(ApiError::coded(403, NO_GRANT));
    }
    crate::form::strict(&body, CREATE_KEYS)?;
    let mut e = Errors::default();
    let ig = keep(&mut e, "ig", pk(&mut tx, "interest_group", body.get("ig")).await?).flatten();
    let org = keep(&mut e, "org", pk(&mut tx, "organization", body.get("org")).await?).flatten();
    let kind = keep(&mut e, "type", kind(&body));
    let f = fields(&body, false, &mut e);
    let (Some(kind), Some(title), Some(description), true) =
        (kind, f.title.clone(), f.description.clone(), e.is_empty())
    else {
        return Err(e.into_message_error());
    };
    if ig.is_none() && org.is_none() {
        return Err(general(NO_TARGET));
    }
    let (starts_at, ends_at) = (f.starts_at.flatten(), f.ends_at.flatten());
    if !in_order(starts_at, ends_at) {
        return Err(general(START_BEFORE_END));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO ig_opportunity (id, ig_id, org_id, type, title, description, eligibility, application_url, \
         starts_at, ends_at, status, created_by, created_at, updated_by, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'DRAFT', ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&ig)
    .bind(&org)
    .bind(kind)
    .bind(&title)
    .bind(&description)
    .bind(f.eligibility.flatten())
    .bind(f.application_url.flatten())
    .bind(starts_at)
    .bind(ends_at)
    .bind(me)
    .bind(now)
    .bind(me)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    log(&mut tx, me, &id, json!({"status": "DRAFT", "title": title})).await?;
    let mut row = by_id(&mut tx, &id).await?;
    tx.commit().await?;
    // Django answers from the saved instance, whose times keep their fraction.
    (row.created_at, row.updated_at, row.starts_at, row.ends_at) = (now, now, starts_at, ends_at);
    Ok(ok_with(&Message::general("Opportunity created successfully."), &row.json()))
}

/// PATCH `opportunities/{id}/`.
///
/// # Errors
/// 403 without the Mentor role, Django's coded 403 and 404, field errors,
/// or a failed query.
pub async fn update(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    require_active(&mut tx, me, "edit").await?;
    let old = own(&mut tx, &id, me, true).await?;
    crate::form::strict(&body, UPDATE_KEYS)?;
    let mut e = Errors::default();
    let f = fields(&body, true, &mut e);
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    let starts_at = f.starts_at.unwrap_or(old.starts_at);
    let ends_at = f.ends_at.unwrap_or(old.ends_at);
    if !in_order(starts_at, ends_at) {
        return Err(general(START_BEFORE_END));
    }
    let now = now_micros();
    sqlx::query(
        "UPDATE ig_opportunity SET title = ?, description = ?, eligibility = ?, application_url = ?, starts_at = ?, \
         ends_at = ?, updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(f.title.unwrap_or(old.title))
    .bind(f.description.unwrap_or(old.description))
    .bind(f.eligibility.unwrap_or(old.eligibility))
    .bind(f.application_url.unwrap_or(old.application_url))
    .bind(starts_at)
    .bind(ends_at)
    .bind(me)
    .bind(now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    let mut row = by_id(&mut tx, &id).await?;
    tx.commit().await?;
    row.updated_at = now;
    if f.starts_at.is_some() {
        row.starts_at = starts_at;
    }
    if f.ends_at.is_some() {
        row.ends_at = ends_at;
    }
    Ok(ok_with(&Message::general("Opportunity updated successfully."), &row.json()))
}

/// Moves the locked opportunity `id` from `from` to `to`; false when it is
/// not in `from`. `updated_at` is left alone (`update_fields`).
async fn transition(conn: &mut MySqlConnection, id: &str, me: &str, from: &str, to: &str) -> sqlx::Result<bool> {
    let done = sqlx::query("UPDATE ig_opportunity SET status = ?, updated_by = ? WHERE id = ? AND status = ?")
        .bind(to)
        .bind(me)
        .bind(id)
        .bind(from)
        .execute(conn)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// DELETE `opportunities/{id}/`: archived, whatever its status.
///
/// # Errors
/// 403 without the Mentor role, the coded 404, or a failed query.
pub async fn archive(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    own(&mut tx, &id, user.id(), true).await?;
    sqlx::query("UPDATE ig_opportunity SET status = 'ARCHIVED', updated_by = ? WHERE id = ?")
        .bind(user.id())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ok_message("Opportunity archived successfully."))
}

/// POST `opportunities/{id}/publish/`: DRAFT to PUBLISHED, audited.
///
/// # Errors
/// 403 without the Mentor role, the coded 403 and 404, 400 when not a
/// draft, or a failed query.
pub async fn publish(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    require_active(&mut tx, user.id(), "publish").await?;
    own(&mut tx, &id, user.id(), true).await?;
    if !transition(&mut tx, &id, user.id(), "DRAFT", "PUBLISHED").await? {
        return Err(ApiError::bad("Only draft opportunities can be published."));
    }
    log(&mut tx, user.id(), &id, json!({"status": "PUBLISHED"})).await?;
    tx.commit().await?;
    Ok(ok_message("Opportunity published successfully."))
}

/// POST `opportunities/{id}/close/`: PUBLISHED to CLOSED.
///
/// # Errors
/// 403 without the Mentor role, the coded 403 and 404, 400 when not
/// published, or a failed query.
pub async fn close(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    require_active(&mut tx, user.id(), "close").await?;
    own(&mut tx, &id, user.id(), true).await?;
    if !transition(&mut tx, &id, user.id(), "PUBLISHED", "CLOSED").await? {
        return Err(ApiError::bad("Only published opportunities can be closed."));
    }
    tx.commit().await?;
    Ok(ok_message("Opportunity closed successfully."))
}
