//! Interest group sponsorship (Django `ig_sponsorship_views.py`):
//! `POST ig-sponsorship/{ig_id}/` (`IgSponsorshipRequestAPI`),
//! `GET ig-sponsorship/pending/` (`IgSponsorshipPendingListAPI`),
//! `PATCH ig-sponsorship/{ig_id}/review/` (`IgSponsorshipReviewAPI`) and
//! `GET ig-sponsorship/{ig_id}/metrics/` (`IgSponsorshipMetricsAPI`).
//!
//! The owner or a co-admin asks to sponsor a group; the group row is locked
//! while another company's approved or pending claim is checked, and a
//! sponsor asking again for its own approved group is refused instead of
//! being put back to pending (W4-COM-17). Every verified Admin is told
//! (W4-COM-21). Admins review the queue (W4-COM-33); `approve` is a strict boolean,
//! default true (W4-COM-11), a rejection clears the sponsor, and the owner
//! is told either way (W4-COM-35). The sponsor reads the group's health:
//! learners, live tasks, approved completions (W4-COM-14) and sessions that
//! are not deleted (W4-COM-36), over the last 30 days.

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::{Duration, NaiveDateTime};
use notify::write::{Note, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::{Body, Errors};
use platform::permission::Permission;
use platform::time::{drf_datetime, now_micros};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::CompaniesState;
use crate::actor::{self, wanted};
use crate::form::checks::flag;
use crate::staff::{MANAGERS, MAX_ROWS, managing};

/// The verified, active Admins holders who hear of a request (W4-COM-21).
const ADMINS: &str = concat!(
    "SELECT DISTINCT rl.user_id FROM user_role_link rl JOIN role r ON r.id = rl.role_id
       JOIN user u ON u.id = rl.user_id WHERE r.title = ? AND ",
    platform::held_link!("rl"),
    " AND ",
    platform::active_user!(),
    " ORDER BY rl.user_id"
);

/// Why `company` may not ask to sponsor a group in `state` (sponsor,
/// status), or `None` when it may.
///
/// ```
/// use companies::sponsor::refusal;
/// assert_eq!(refusal("c1", Some("c2"), Some("approved")), Some("This Interest Group is already sponsored by another company."));
/// assert_eq!(refusal("c1", Some("c1"), Some("approved")), Some("This Interest Group is already sponsored by your company."));
/// assert_eq!(refusal("c1", Some("c1"), Some("pending")), None);
/// assert_eq!(refusal("c1", None, Some("rejected")), None);
/// ```
pub fn refusal(company: &str, sponsor: Option<&str>, status: Option<&str>) -> Option<&'static str> {
    let other = sponsor.is_some_and(|s| s != company);
    match status {
        Some("approved") if other => Some("This Interest Group is already sponsored by another company."),
        Some("approved") if sponsor.is_some() => Some("This Interest Group is already sponsored by your company."),
        Some("pending") if other => {
            Some("This Interest Group already has a pending sponsorship request from another company.")
        }
        _ => None,
    }
}

#[derive(sqlx::FromRow)]
struct Group {
    name: String,
    sponsor_company_id: Option<String>,
    sponsor_status: Option<String>,
}

/// `POST ig-sponsorship/{ig_id}/`.
pub async fn request(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(ig): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let a = managing(&st.core.pool, user.id(), raw.as_deref(), MANAGERS).await?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<Group> =
        sqlx::query_as("SELECT name, sponsor_company_id, sponsor_status FROM interest_group WHERE id = ? FOR UPDATE")
            .bind(&ig)
            .fetch_optional(&mut *tx)
            .await?;
    let g = found.ok_or_else(|| ApiError::coded(404, "Interest Group not found."))?;
    if let Some(text) = refusal(&a.company.id, g.sponsor_company_id.as_deref(), g.sponsor_status.as_deref()) {
        return Err(ApiError::bad(text));
    }
    sqlx::query(
        "UPDATE interest_group SET sponsor_company_id = ?, sponsor_status = 'pending', updated_by = ?, updated_at = ?
          WHERE id = ?",
    )
    .bind(&a.company.id)
    .bind(user.id())
    .bind(now_micros())
    .bind(&ig)
    .execute(&mut *tx)
    .await?;
    let admins: Vec<String> =
        sqlx::query_scalar(ADMINS).bind(platform::permission::role::ADMINS).fetch_all(&mut *tx).await?;
    let description = format!("{} has requested to sponsor the '{}' Interest Group.", a.company.name, g.name);
    let note = Note {
        title: "New IG Sponsorship Request",
        description: &description,
        button: Some("Review"),
        url: None,
        created_by: user.id(),
    };
    let mut out = Outbox::new();
    let to: Vec<&str> = admins.iter().map(String::as_str).collect();
    out.personal(&mut tx, &to, &note).await?;
    out.commit(tx, &st.core.django_cache).await?;
    Ok(ok_message("Sponsorship request submitted. Awaiting admin approval."))
}

#[derive(sqlx::FromRow)]
struct Pending {
    ig_id: String,
    ig_name: String,
    company_id: String,
    company_name: String,
    requested_at: NaiveDateTime,
}

/// `GET ig-sponsorship/pending/`: the review queue, newest request first.
pub async fn pending(State(st): State<CompaniesState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CompanyView).await?;
    let sql = format!(
        "SELECT g.id AS ig_id, g.name AS ig_name, c.id AS company_id, c.name AS company_name, g.updated_at AS requested_at
           FROM interest_group g JOIN company c ON c.id = g.sponsor_company_id
          WHERE g.sponsor_status = 'pending' ORDER BY g.updated_at DESC, g.id LIMIT {MAX_ROWS}"
    );
    let rows: Vec<Pending> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&st.core.pool).await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|p| {
            json!({"ig_id": p.ig_id, "ig_name": p.ig_name, "company_id": p.company_id,
                   "company_name": p.company_name, "requested_at": drf_datetime(p.requested_at)})
        })
        .collect();
    Ok(ok(&data))
}

/// `PATCH ig-sponsorship/{ig_id}/review/`.
pub async fn review(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(ig): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CompanyReviewSponsorship).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String)> = sqlx::query_as(
        "SELECT g.name, c.company_user_id FROM interest_group g JOIN company c ON c.id = g.sponsor_company_id
          WHERE g.id = ? AND g.sponsor_status = 'pending' FOR UPDATE",
    )
    .bind(&ig)
    .fetch_optional(&mut *tx)
    .await?;
    let (name, owner) =
        found.ok_or_else(|| ApiError::coded(404, "No pending sponsorship request found for this Interest Group."))?;
    let approve = flag(&body, "approve").map_err(Errors::into_message_error)?;
    let (status, word, title) = if approve {
        ("approved", "approved", "IG Sponsorship Approved")
    } else {
        ("rejected", "rejected", "IG Sponsorship Rejected")
    };
    sqlx::query(
        "UPDATE interest_group SET sponsor_status = ?,
                sponsor_company_id = IF(? = 'approved', sponsor_company_id, NULL), updated_by = ?, updated_at = ?
          WHERE id = ?",
    )
    .bind(status)
    .bind(status)
    .bind(user.id())
    .bind(now_micros())
    .bind(&ig)
    .execute(&mut *tx)
    .await?;
    let description = format!("Your sponsorship request for '{name}' was {word}.");
    let note = Note { title, description: &description, button: None, url: None, created_by: user.id() };
    let mut out = Outbox::new();
    out.personal(&mut tx, &[owner.as_str()], &note).await?;
    out.commit(tx, &st.core.django_cache).await?;
    Ok(ok_message(format!("IG sponsorship {word} successfully.")))
}

/// The four 30-day counts of `ig`, from `since`.
async fn activity(
    conn: &mut MySqlConnection,
    ig: &str,
    since: NaiveDateTime,
) -> sqlx::Result<(i64, i64, i64, i64, i64)> {
    sqlx::query_as(
        "SELECT
            (SELECT COUNT(*) FROM user_ig_link l WHERE l.ig_id = ? AND l.assignment_type = 'LEARNER' AND l.is_active = 1),
            (SELECT COUNT(*) FROM user_ig_link l WHERE l.ig_id = ? AND l.assignment_type = 'LEARNER' AND l.is_active = 1
                AND l.created_at >= ?),
            (SELECT COUNT(*) FROM task_list t WHERE t.ig_id = ? AND t.active = 1 AND t.is_deleted = 0),
            (SELECT COUNT(*) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
              WHERE t.ig_id = ? AND k.appraiser_approved = 1 AND k.created_at >= ?),
            (SELECT COUNT(*) FROM mentorship_session s WHERE s.session_type = 'IG_SESSION' AND s.entity_id = ?
                AND s.is_deleted = 0 AND s.starts_at >= ?)",
    )
    .bind(ig)
    .bind(ig)
    .bind(since)
    .bind(ig)
    .bind(ig)
    .bind(since)
    .bind(ig)
    .bind(since)
    .fetch_one(conn)
    .await
}

/// `GET ig-sponsorship/{ig_id}/metrics/`.
pub async fn metrics(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(ig): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let a = actor::manager(&mut conn, user.id(), wanted(raw.as_deref()).as_deref(), MANAGERS).await?;
    let name: Option<String> = sqlx::query_scalar(
        "SELECT name FROM interest_group WHERE id = ? AND sponsor_status = 'approved' AND sponsor_company_id = ?",
    )
    .bind(&ig)
    .bind(&a.company.id)
    .fetch_optional(&mut *conn)
    .await?;
    let name = name.ok_or_else(|| ApiError::coded(404, "This Interest Group is not sponsored by your company."))?;
    let (total, new, tasks, done, sessions) = activity(&mut conn, &ig, now_micros() - Duration::days(30)).await?;
    Ok(ok(&json!({
        "ig_id": ig,
        "ig_name": name,
        "membership": {"total_members": total, "new_members_last_30_days": new},
        "activity_level": {
            "active_tasks": tasks,
            "task_completions_last_30_days": done,
            "sessions_last_30_days": sessions,
        },
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_claim_of_another_company_blocks_and_ones_own_does_not() {
        assert_eq!(
            refusal("c1", Some("c2"), Some("pending")),
            Some("This Interest Group already has a pending sponsorship request from another company.")
        );
        assert_eq!(refusal("c1", Some("c2"), Some("rejected")), None);
        assert_eq!(refusal("c1", None, Some("approved")), None);
        assert_eq!(refusal("c1", None, None), None);
    }

    #[test]
    fn admins_are_held_links_of_active_users() {
        assert!(ADMINS.contains("rl.verified = 1") && ADMINS.contains("suspended_at"));
    }
}
