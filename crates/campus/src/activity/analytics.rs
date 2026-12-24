//! `GET analytics/karma-trend/` and `GET analytics/growth/`: Django's `CampusKarmaTrendAPI` and
//! `CampusGrowthAPI` (`api/dashboard/campus/analytics_views.py`).
//!
//! - **Karma trend**: the approved karma the college's members ([`Scope::members`]) earned per UTC day over
//!   the last `days` days (`days` as Python's `int()` reads it, clamped to 1..=365; 7 when missing or
//!   unreadable). Django joined each log to every verified link of its user, so a member with two links
//!   counted twice (W3-CMP-9).
//! - **Growth**: members who joined (a verified, non-alumni link made in the window) and circles formed in
//!   the last 30 days against the 30 before, each member once.
//!
//! Both answers are kept [`TTL`] per college (and `days`) in the state's cache ([`Analytics`]), empty ones too
//! (Django recomputed an empty trend on every call, W3-CMP-14). Django's Redis keys are neither read nor
//! written.

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime, Utc};
use moka::future::Cache;
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_last;
use platform::py;
use platform::sql::Arg;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::CampusState;
use crate::scope::{MEMBER_LINKS, Scope};
use crate::staff::{self, NoCollege};

/// How long an answer is kept (Django's 15 minutes).
pub const TTL: Duration = Duration::from_mins(15);
/// The trend's window when `days` is missing or unreadable.
pub const DEFAULT_DAYS: i64 = 7;

/// What a cached answer is for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// The karma trend of a college over a number of days.
    Trend(String, i64),
    /// The growth cards of a college.
    Growth(String),
}

/// The cache of envelope bytes per [`Key`].
pub type Analytics = Cache<Key, Bytes>;

/// A fresh [`Analytics`] cache.
pub fn cache() -> Analytics {
    Cache::builder().max_capacity(10_000).time_to_live(TTL).build()
}

/// The trend's window in days.
///
/// ```
/// use campus::activity::analytics::days;
/// assert_eq!(days(Some("days=30")), 30);
/// assert_eq!(days(Some("days=0")), 1);
/// assert_eq!(days(Some("days=9999")), 365);
/// assert_eq!(days(Some("days=1.5")), 7);
/// assert_eq!(days(None), 7);
/// ```
pub fn days(raw: Option<&str>) -> i64 {
    query_last(raw, "days")
        .and_then(|d| py::int(&d))
        .map_or(DEFAULT_DAYS, |n| i64::try_from(n.clamp(1, 365)).unwrap_or(DEFAULT_DAYS))
}

/// One growth card.
///
/// ```
/// use campus::activity::analytics::card;
/// let c = card("members", "Members joined", 3, 5);
/// assert_eq!(c["delta"], -2);
/// assert_eq!(c["delta_type"], "decrease");
/// assert_eq!(card("members", "Members joined", 5, 5)["delta_type"], "increase");
/// ```
pub fn card(key: &str, label: &str, value: i64, before: i64) -> Value {
    let kind = if value >= before { "increase" } else { "decrease" };
    json!({"key": key, "label": label, "value": value, "delta": value - before, "delta_type": kind, "period": "30d"})
}

/// The trend rows of `org` since `since`.
async fn trend(pool: &MySqlPool, org: &str, since: NaiveDateTime) -> sqlx::Result<Vec<Value>> {
    let members = Scope::College(org.to_owned()).members();
    let sql = format!(
        "SELECT DATE(k.created_at) AS day, CAST(SUM(k.karma) AS SIGNED) AS total
           FROM karma_activity_log k JOIN `user` u ON u.id = k.user_id
          WHERE {} AND k.created_at >= ? AND k.appraiser_approved = 1 GROUP BY day ORDER BY day",
        members.sql()
    );
    let mut args = members.args().to_vec();
    args.push(Arg::Time(since));
    let rows: Vec<(NaiveDate, i64)> =
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_all(pool).await?;
    Ok(rows.into_iter().map(|(day, total)| json!({"date": day.to_string(), "total_karma": total})).collect())
}

/// The two growth cards of `org` at `now`.
async fn growth_cards(pool: &MySqlPool, org: &str, now: NaiveDateTime) -> sqlx::Result<Vec<Value>> {
    let (current, previous) = (now - chrono::Duration::days(30), now - chrono::Duration::days(60));
    let window = [Arg::Time(current), Arg::Time(previous), Arg::Time(current)];
    let mut links = Scope::College(org.to_owned()).member_links();
    links.and("m.is_alumni = 0", []);
    let sql = format!(
        "SELECT COUNT(DISTINCT CASE WHEN m.created_at >= ? THEN u.id END),
                COUNT(DISTINCT CASE WHEN m.created_at >= ? AND m.created_at < ? THEN u.id END)
           FROM {MEMBER_LINKS} WHERE {}",
        links.sql()
    );
    let args: Vec<Arg> = window.iter().chain(links.args()).cloned().collect();
    let (members, members_before): (i64, i64) =
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_one(pool).await?;
    let (circles, circles_before): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(CASE WHEN created_at >= ? THEN 1 END), COUNT(CASE WHEN created_at >= ? AND created_at < ? THEN 1 END)
           FROM learning_circle WHERE org_id = ?",
    )
    .bind(current)
    .bind(previous)
    .bind(current)
    .bind(org)
    .fetch_one(pool)
    .await?;
    Ok(vec![
        card("members", "Members joined", members, members_before),
        card("learning_circles", "Learning Circles formed", circles, circles_before),
    ])
}

/// The cached envelope of `key`, built by `build` on a miss.
async fn cached<F>(st: &CampusState, key: Key, build: F) -> ApiResult<Response>
where
    F: Future<Output = sqlx::Result<Vec<Value>>>,
{
    platform::memo::envelope(&st.analytics, key, "campus analytics", async move {
        let data = build.await?;
        envelope::success_bytes(&data).map_err(ApiError::internal)
    })
    .await
}

/// `GET analytics/karma-trend/`.
///
/// # Errors
/// The gate's refusal, or a failed query.
pub async fn karma_trend(
    State(st): State<CampusState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Context).await?;
    let days = days(raw.as_deref());
    let since = Utc::now().naive_utc() - chrono::Duration::days(days);
    let pool = st.core.pool.clone();
    let key = Key::Trend(org.clone(), days);
    cached(&st, key, async move { trend(&pool, &org, since).await }).await
}

/// `GET analytics/growth/`.
///
/// # Errors
/// The gate's refusal, or a failed query.
pub async fn growth(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Context).await?;
    let pool = st.core.pool.clone();
    let key = Key::Growth(org.clone());
    cached(&st, key, async move { growth_cards(&pool, &org, Utc::now().naive_utc()).await }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_has_django_keys_in_order() {
        let c = card("learning_circles", "Learning Circles formed", 2, 0);
        let keys: Vec<&str> = c.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["key", "label", "value", "delta", "delta_type", "period"]);
        assert_eq!(c["delta"], 2);
        assert_eq!(c["period"], "30d");
    }

    #[test]
    fn days_take_the_last_value_python_reads() {
        assert_eq!(days(Some("days=3&days=+1_0")), 10);
        assert_eq!(days(Some("days=-4")), 1);
        assert_eq!(days(Some("days=")), DEFAULT_DAYS);
        assert_eq!(days(Some("days=99999999999999999999999999999")), 365);
    }

    #[test]
    fn keys_tell_colleges_and_windows_apart() {
        assert_ne!(Key::Trend("a".into(), 7), Key::Trend("a".into(), 30));
        assert_ne!(Key::Trend("a".into(), 7), Key::Trend("b".into(), 7));
        assert_ne!(Key::Growth("a".into()), Key::Growth("b".into()));
    }
}
