//! The Admin's sessions (Django `AdminSessionListAPI` and
//! `AdminSessionVerifyAPI`, session_views.py:244-340, and
//! `AdminSessionVerifySerializer`, serializers.py:1451-1503).
//!
//! Allowed changes: PENDING_APPROVAL to SCHEDULED or REJECTED, SCHEDULED to
//! CANCELLED. `apply_to_series` changes the rest of the series that is in
//! the same state.

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, Errors, boolean_field};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where, execute};
use platform::time::{now_micros, whole_second};
use serde_json::Value;

use super::form::{keep, present};
use super::{FROM, NOT_FOUND, Row, SELECT, items};
use crate::MentorsState;

/// The Admin list's sort keys.
const SORT: SortMap =
    SortMap(&[("starts_at", &["s.starts_at"]), ("created_at", &["s.created_at"]), ("status", &["s.status"])]);

/// The Admin list's filter: live sessions, `status`, `ig_id` (IG sessions
/// of that group) and the search box (title, creator's name).
///
/// ```
/// let w = mentors::sessions::admin::filter(Some("status=SCHEDULED&ig_id=g1"));
/// assert!(w.sql().contains("s.session_type = 'IG_SESSION'"));
/// assert_eq!(w.args().len(), 2);
/// ```
pub fn filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("s.is_deleted = 0", []);
    if let Some(status) = query_last(raw, "status").filter(|v| !v.is_empty()) {
        w.and("s.status = ?", [Arg::Str(status)]);
    }
    if let Some(ig) = query_last(raw, "ig_id").filter(|v| !v.is_empty()) {
        w.and("s.entity_id = ? AND s.session_type = 'IG_SESSION'", [Arg::Str(ig)]);
    }
    w.search(&["s.title", "u.full_name"], PageQuery::parse(raw).search.as_deref());
    w
}

/// GET `session/admin/list/`.
///
/// # Errors
/// 403 for a non-Admin, or a failed query.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorView).await?;
    let w = filter(raw.as_deref());
    let list = List { count_from: FROM, select: SELECT, sort: SORT, tiebreak: "s.id", default_order: "s.id ASC" };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    Ok(paged::respond(&items(&page.rows), &page.pagination))
}

/// Whether an Admin may move a session from `from` to `to` (exact values,
/// as Django compares the request text).
///
/// ```
/// use mentors::sessions::admin::allowed;
/// assert!(allowed("PENDING_APPROVAL", "SCHEDULED") && allowed("PENDING_APPROVAL", "REJECTED"));
/// assert!(allowed("SCHEDULED", "CANCELLED"));
/// assert!(!allowed("SCHEDULED", "REJECTED") && !allowed("PENDING_APPROVAL", "scheduled"));
/// assert!(!allowed("COMPLETED", "CANCELLED"));
/// ```
pub fn allowed(from: &str, to: &str) -> bool {
    (from.eq_ignore_ascii_case("PENDING_APPROVAL") && ["SCHEDULED", "REJECTED"].contains(&to))
        || (from.eq_ignore_ascii_case("SCHEDULED") && to == "CANCELLED")
}

/// PATCH `session/admin/verify/{id}/`.
///
/// # Errors
/// 403 for a non-Admin, Django's 404 and transition refusal, DRF's errors,
/// or a failed write.
pub async fn verify(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorVerifySession).await?;
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String, Option<bool>, Option<String>)> = sqlx::query_as(
        "SELECT id, status, is_recurring, parent_session_id FROM mentorship_session WHERE id = ? AND is_deleted = 0 \
         FOR UPDATE",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?;
    let (sid, from, recurring, parent) = found.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    let to = body.get("status").and_then(Value::as_str).unwrap_or_default().to_owned();
    if !allowed(&from, &to) {
        return Err(ApiError::bad("Invalid status transition for this session."));
    }
    crate::form::strict(&body, &["status", "apply_to_series"])?;
    let mut e = Errors::default();
    let series = keep(&mut e, "apply_to_series", present(&body, "apply_to_series", |v| boolean_field(v, false)))
        .flatten()
        .flatten()
        .unwrap_or(false);
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    let now = now_micros();
    let approve = if to == "SCHEDULED" { ", approved_by = ?, approved_at = ?" } else { "" };
    let set = |args: &mut Vec<Arg>| {
        args.extend([Arg::Str(to.clone()), Arg::Str(me.to_owned()), Arg::Time(now)]);
        if to == "SCHEDULED" {
            // `approved_at` is Django's `get_current_utc_time()`: whole seconds.
            args.extend([Arg::Str(me.to_owned()), Arg::Time(whole_second(now))]);
        }
    };
    let mut args = Vec::new();
    set(&mut args);
    args.push(Arg::Str(sid.clone()));
    let sql = format!("UPDATE mentorship_session SET status = ?, updated_by = ?, updated_at = ?{approve} WHERE id = ?");
    execute(&mut tx, sql, args).await?;
    if series {
        let root = parent.unwrap_or_else(|| sid.clone());
        let mut args = Vec::new();
        set(&mut args);
        args.extend([Arg::Str(root.clone()), Arg::Str(root), Arg::Str(from), Arg::Str(sid)]);
        let sql = format!(
            "UPDATE mentorship_session SET status = ?, updated_by = ?, updated_at = ?{approve} \
             WHERE (id = ? OR parent_session_id = ?) AND status = ? AND is_deleted = 0 AND id <> ?"
        );
        execute(&mut tx, sql, args).await?;
    }
    tx.commit().await?;
    Ok(ok_message(if series && recurring == Some(true) {
        format!("Session and its pending series chain updated to {to} successfully.")
    } else {
        format!("Session status updated to {to} successfully.")
    }))
}
