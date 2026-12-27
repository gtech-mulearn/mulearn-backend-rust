//! `admin/deactivated/`, `admin/deactivate/{id}/`, `admin/reactivate/{id}/`
//! (Django admin_views.py `MentorDeactivatedListAPI`,
//! `MentorDeactivationAPI`, `MentorReactivationAPI`).
//!
//! Deactivation sets `user_mentor.is_active` only; the grants, the role and
//! the persona stay (Q5: what a deactivated mentor shows is decided where
//! it is read).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use notify::write::Note;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, CharSpec, Errors};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::Where;
use platform::time::now_micros;
use serde_json::json;

use crate::profiles::{self, Audience, MentorRow};
use crate::{MentorsState, form, model};

/// `user_mentor`, the table the audit rows name.
const PROFILE_TABLE: &str = "user_mentor";

/// GET `admin/deactivated/`: deactivated profiles, newest change first.
///
/// # Errors
/// 403 for non-Admins, or a failed query.
pub async fn deactivated(
    State(st): State<MentorsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorView).await?;
    let mut w = Where::default();
    w.and("m.is_active = 0", [])
        .search(&["u.full_name", "u.muid", "u.email"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let list = List {
        count_from: "FROM user_mentor m JOIN `user` u ON u.id = m.user_id",
        select: profiles::MENTOR_SELECT,
        sort: SortMap(&[("updated_at", &["m.updated_at"])]),
        tiebreak: "m.id",
        default_order: "m.updated_at DESC, m.id",
    };
    let page = list.fetch::<MentorRow>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let data = profiles::details(&mut conn, &page.rows, Audience::Full).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// Locks profile `id`; 404 when it is missing.
async fn locked(tx: &mut sqlx::Transaction<'_, sqlx::MySql>, id: &str) -> ApiResult<MentorRow> {
    let sql = format!("{} WHERE m.id = ? FOR UPDATE", profiles::MENTOR_SELECT);
    let found: Option<MentorRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut **tx).await?;
    found.ok_or_else(|| ApiError::coded(404, model::NO_PROFILE))
}

/// Sets the flag, writes the audit row and tells the mentor.
async fn flip(
    st: &MentorsState,
    mut tx: sqlx::Transaction<'_, sqlx::MySql>,
    m: &MentorRow,
    admin: &str,
    on: (bool, Option<&str>),
    note: (&str, &str, &str, &str),
) -> ApiResult<()> {
    let (active, reason) = on;
    sqlx::query("UPDATE user_mentor SET is_active = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(active)
        .bind(admin)
        .bind(now_micros())
        .bind(&m.id)
        .execute(&mut *tx)
        .await?;
    let (action, data, remarks) = match reason {
        Some(r) => (
            Action::MentorDeactivate,
            json!({"is_active": false, "reason": r}),
            format!("Mentor {} deactivated by admin. Reason: {r}", m.user_full_name),
        ),
        None => (
            Action::MentorReactivate,
            json!({"is_active": true}),
            format!("Mentor {} reactivated by admin.", m.user_full_name),
        ),
    };
    let entry = Entry {
        action,
        actor_id: admin,
        subject_id: Some(&m.user_id),
        ig_id: None,
        entity_name: PROFILE_TABLE,
        entity_id: &m.id,
        old_data: None,
        new_data: Some(data),
        remarks: Some(remarks),
    };
    audit::record(&mut tx, entry).await?;
    let (title, description, button, path) = note;
    let url = format!("{}{path}", st.core.settings.fr_domain_name);
    let mut out = Outbox::new(&st.core);
    let n = Note { title, description, button: Some(button), url: Some(&url), created_by: admin };
    out.personal(&mut tx, &[m.user_id.as_str()], &n).await?;
    out.commit(tx).await?;
    Ok(())
}

/// POST `admin/deactivate/{id}/` with a `reason` (≤ 500, safe text).
///
/// # Errors
/// 403, 404, Django's 400s, or a failed query.
pub async fn deactivate(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorDeactivate).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let m = locked(&mut tx, &id).await?;
    if !m.is_active {
        return Err(ApiError::bad("Mentor is already deactivated."));
    }
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let spec = CharSpec { max_length: Some(500), allow_null: false, allow_blank: false, trim: true };
    let reason =
        match body.char("reason", &spec, true).and_then(|r| r.map(|v| form::safe_text(&v).map(|()| v)).transpose()) {
            Ok(Some(r)) => r,
            Ok(None) => String::new(),
            Err(msg) => {
                let mut e = Errors::default();
                e.add("reason", msg);
                return Err(e.into_message_error());
            }
        };
    let text = format!("Your mentor account has been temporarily deactivated by an administrator. Reason: {reason}");
    let note = ("Your Mentor Account has been Deactivated", text.as_str(), "Contact Support", "/contact-us");
    flip(&st, tx, &m, user.id(), (false, Some(&reason)), note).await?;
    Ok(ok_message("Mentor deactivated successfully."))
}

/// POST `admin/reactivate/{id}/`.
///
/// # Errors
/// 403, 404, 400 when active, or a failed query.
pub async fn reactivate(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::MentorDeactivate).await?;
    let mut tx = st.core.pool.begin().await?;
    let m = locked(&mut tx, &id).await?;
    if m.is_active {
        return Err(ApiError::bad("Mentor is already active."));
    }
    let note = (
        "Your Mentor Account has been Reactivated",
        "Your mentor account has been reactivated. You can now resume your mentor activities.",
        "Go to Dashboard",
        "/dashboard",
    );
    flip(&st, tx, &m, user.id(), (true, None), note).await?;
    Ok(ok_message("Mentor reactivated successfully."))
}
