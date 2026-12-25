//! GET `overview/` (Django `MentorOverviewAPI`, mentor_views.py:1192-1230,
//! `dash_mentor_helper.get_mentor_overview` and the `_compute_*_metrics`
//! helpers, :335-553): the numbers of each scope the mentor holds.
//!
//! The scopes are [`crate::scopes::of`] (W4-MEN-9): campus, company and
//! interest group grants, each with one query of counts, kept 15 minutes
//! under Django's key `mentor_dash_scope:{type}:{id}` (a Rust-owned cache;
//! no Django reader). The keys are Django's; pending reviews count
//! submissions no appraiser has decided, completed ones those decided, and
//! company learners are verified members (Q7, W4-MEN-19).

use std::time::Duration;

use axum::extract::State;
use axum::response::Response;
use moka::future::Cache;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::{MySqlPool, Row};

use crate::MentorsState;
use crate::model::Tier;

/// Metrics by cache key.
pub type Metrics = Cache<String, Value>;

/// How long a scope's numbers are kept (`CACHE_TTL`).
pub const FRESH: Duration = Duration::from_mins(15);

/// An empty metrics cache.
pub fn metrics_cache() -> Metrics {
    Cache::builder().max_capacity(10_000).time_to_live(FRESH).build()
}

/// The cache key of one scope.
///
/// ```
/// assert_eq!(mentors::overview::key("IG_MENTOR", "ig-1"), "mentor_dash_scope:IG_MENTOR:ig-1");
/// ```
pub fn key(scope_type: &str, scope_id: &str) -> String {
    format!("mentor_dash_scope:{scope_type}:{scope_id}")
}

/// Sessions of one entity: upcoming (not cancelled or rejected) and
/// completed. Binds entity, type, now, entity, type.
const SESSIONS: &str = "(SELECT COUNT(*) FROM mentorship_session s WHERE s.entity_id = ? AND s.session_type = ? \
     AND s.starts_at > ? AND s.is_deleted = 0 AND s.status NOT IN ('CANCELLED', 'REJECTED')), \
     (SELECT COUNT(*) FROM mentorship_session s WHERE s.entity_id = ? AND s.session_type = ? \
     AND s.status = 'COMPLETED' AND s.is_deleted = 0)";

/// Counts of a campus (binds org ×3, then the sessions).
const CAMPUS: &str = "SELECT \
     (SELECT COUNT(*) FROM user_organization_link l WHERE l.org_id = ? AND l.verified = 1), \
     (SELECT COUNT(*) FROM user_organization_link l JOIN wallet w ON w.user_id = l.user_id \
      WHERE l.org_id = ? AND l.verified = 1 AND w.karma_last_updated_at >= ?), \
     (SELECT COUNT(*) FROM learning_circle c WHERE c.org_id = ?), \
     (SELECT COUNT(*) FROM karma_activity_log k WHERE k.appraiser_approved IS NULL AND EXISTS \
      (SELECT 1 FROM user_organization_link l WHERE l.user_id = k.user_id AND l.org_id = ? AND l.verified = 1)), \
     (SELECT COUNT(*) FROM task_list t WHERE t.org_id = ? AND t.active = 1), ";

/// Counts of a company.
const COMPANY: &str = "SELECT \
     (SELECT COUNT(*) FROM user_organization_link l WHERE l.org_id = ? AND l.verified = 1), \
     (SELECT COUNT(*) FROM user_organization_link l JOIN wallet w ON w.user_id = l.user_id \
      WHERE l.org_id = ? AND l.verified = 1 AND w.karma_last_updated_at >= ?), \
     (SELECT COUNT(*) FROM task_list t WHERE t.org_id = ? AND t.active = 1), \
     (SELECT COUNT(*) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id \
      WHERE t.org_id = ? AND k.appraiser_approved IS NULL), \
     (SELECT COUNT(*) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id \
      WHERE t.org_id = ? AND k.appraiser_approved IS NOT NULL), \
     (SELECT COUNT(*) FROM ig_opportunity o WHERE o.org_id = ? AND o.status = 'PUBLISHED'), ";

/// Counts of an interest group.
const IG: &str = "SELECT \
     (SELECT COUNT(*) FROM user_ig_link l WHERE l.ig_id = ? AND l.assignment_type = 'LEARNER' AND l.is_active = 1), \
     (SELECT COUNT(*) FROM user_ig_link l JOIN wallet w ON w.user_id = l.user_id WHERE l.ig_id = ? \
      AND l.assignment_type = 'LEARNER' AND l.is_active = 1 AND w.karma_last_updated_at >= ?), \
     (SELECT COUNT(*) FROM learning_circle c WHERE c.ig_id = ?), \
     (SELECT COUNT(*) FROM ig_opportunity o WHERE o.ig_id = ? AND o.status = 'PUBLISHED'), \
     (SELECT COUNT(*) FROM task_list t WHERE t.ig_id = ? AND t.active = 1), \
     (SELECT COUNT(*) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id \
      WHERE t.ig_id = ? AND k.appraiser_approved IS NULL), ";

/// The counts of `head` + [`SESSIONS`] for entity `id`, in column order.
/// Every `?` of `head` binds `id` except the third, the 30-day mark.
async fn counts(pool: &MySqlPool, head: &str, id: &str, session_type: &str) -> sqlx::Result<Vec<i64>> {
    let now = now_micros();
    let month_ago = now - chrono::Duration::days(30);
    let sql = format!("{head}{SESSIONS}");
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for i in 0..head.matches('?').count() {
        q = if i == 2 { q.bind(month_ago) } else { q.bind(id) };
    }
    let row = q.bind(id).bind(session_type).bind(now).bind(id).bind(session_type).fetch_one(pool).await?;
    (0..row.len()).map(|i| row.try_get::<i64, _>(i)).collect()
}

/// The first `N` counts (zeros when fewer came back).
///
/// ```
/// assert_eq!(mentors::overview::fixed::<3>(&[1, 2]), [1, 2, 0]);
/// assert_eq!(mentors::overview::fixed::<1>(&[4, 5]), [4]);
/// ```
pub fn fixed<const N: usize>(v: &[i64]) -> [i64; N] {
    std::array::from_fn(|i| v.get(i).copied().unwrap_or(0))
}

/// The metrics of one scope, Django's keys in Django's order.
///
/// # Errors
/// A failed query.
pub async fn compute(pool: &MySqlPool, tier: Tier, id: &str) -> sqlx::Result<Value> {
    Ok(match tier {
        Tier::Campus => {
            let [total, active, circles, pending, tasks, upcoming, completed] =
                fixed(&counts(pool, CAMPUS, id, "CAMPUS_SESSION").await?);
            json!({
                "total_learners": total,
                "active_learners": active,
                "inactive_learners": total - active,
                "upcoming_sessions": upcoming,
                "completed_sessions": completed,
                "campus_learning_circles": circles,
                "pending_task_reviews": pending,
                "campus_tasks": tasks,
            })
        }
        Tier::Company => {
            let [total, active, gigs, pending, done, open, upcoming, completed] =
                fixed(&counts(pool, COMPANY, id, "COMPANY_SESSION").await?);
            json!({
                "total_assigned_learners": total,
                "active_learners": active,
                "inactive_learners": total - active,
                "gigs_tasks": gigs,
                "pending_appraisals": pending,
                "completed_appraisals": done,
                "upcoming_sessions": upcoming,
                "completed_sessions": completed,
                "open_opportunities": open,
            })
        }
        Tier::Ig => {
            let [total, active, circles, open, tasks, pending, upcoming, completed] =
                fixed(&counts(pool, IG, id, "IG_SESSION").await?);
            json!({
                "total_ig_learners": total,
                "active_ig_learners": active,
                "inactive_ig_learners": total - active,
                "upcoming_sessions": upcoming,
                "completed_sessions": completed,
                "pending_tasks": pending,
                "ig_learning_circles": circles,
                "open_opportunities": open,
                "ig_tasks": tasks,
            })
        }
        Tier::Mentor => json!({}),
    })
}

/// GET `overview/`.
///
/// # Errors
/// 403 without scopes, or a failed query.
pub async fn get(State(st): State<MentorsState>, user: AuthUser) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let held = crate::scopes::of(&mut conn, user.id()).await?;
    let wanted: Vec<(Tier, String)> =
        held.iter().filter_map(|s| Some((s.tier().filter(|t| *t != Tier::Mentor)?, s.scope_id.clone()?))).collect();
    if wanted.is_empty() {
        return Err(ApiError::coded(403, "No active mentor scopes found for this user."));
    }
    let names = scope_names(&mut conn, &wanted).await?;
    drop(conn);
    let mut out = Vec::with_capacity(wanted.len());
    for (tier, id) in &wanted {
        let pool = st.core.pool.clone();
        let (t, i) = (*tier, id.clone());
        let metrics =
            platform::memo::get_or_build(&st.overview, key(tier.as_str(), id), "mentor overview", async move {
                compute(&pool, t, &i).await
            })
            .await?;
        out.push(json!({
            "scope_type": tier.as_str(),
            "scope_id": id,
            "scope_name": names.get(&id.to_lowercase()).cloned(),
            "metrics": metrics,
        }));
    }
    Ok(ok_with(&Message::general("Mentor dashboard fetched successfully."), &json!({"scopes": out})))
}

/// The organisation title or group name of each scope id, lower-cased.
async fn scope_names(
    conn: &mut sqlx::MySqlConnection,
    wanted: &[(Tier, String)],
) -> sqlx::Result<std::collections::HashMap<String, String>> {
    let ids = |igs: bool| -> Vec<String> {
        wanted.iter().filter(|w| (w.0 == Tier::Ig) == igs).map(|w| w.1.clone()).collect()
    };
    let mut rows: Vec<(String, String)> =
        platform::sql::fetch_in(&mut *conn, "SELECT id, title FROM organization WHERE id IN ({ids})", &[], &ids(false))
            .await?;
    let groups: Vec<(String, String)> =
        platform::sql::fetch_in(&mut *conn, "SELECT id, name FROM interest_group WHERE id IN ({ids})", &[], &ids(true))
            .await?;
    rows.extend(groups);
    Ok(rows.into_iter().map(|(id, name)| (id.to_lowercase(), name)).collect())
}
