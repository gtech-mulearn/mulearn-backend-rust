//! `GET home-summary/` and `GET member-funnel/`: Django's `CampusDashboardSummaryAPIView` and
//! `CampusMemberFunnelAPIView` (`api/dashboard/campus/dashboard_views.py`).
//!
//! Both read the caller's college; without one they answer 404 with `error_code` `CAMPUS_NOT_FOUND`, as
//! Django did. The summary is `{campus, stat_cards, member_funnel, circle_health, recent_activity}`, its
//! parts read at the same time. What differs from Django (W3-CMP-10):
//! - the cards' `period` is the window asked for (`period` of `7d`, `30d`, `60d` or `90d`, else 30 days),
//!   not always `"30d"`;
//! - "active members" have an approved karma log in that window, and its delta is the change from the
//!   window before (Django counted wallets changed in the window and sent that count again as the delta);
//! - the rank card carries the college's rank ([`Campus::rank`]); Django sent `null`;
//! - `delta_type` follows the delta's sign: `increase`, `decrease` or `neutral`.
//!
//! The funnel counts accounts, not links: `registered` is the active accounts with any link to the
//! college, then its members ([`crate::scope::Scope::members`]): `onboarded`, `active` (an approved log in
//! the last 30 days), `level_2_plus`, and `circle_lead` (members leading a learning circle of the college).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Duration, Utc};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult, Message};
use platform::pagination::query_last;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::campus::{self, Campus, Figures, Windows};
use super::{circles, college_of, not_linked};
use crate::CampusState;
use crate::scope::Scope;

/// The periods the summary knows, with their days; anything else is 30 days.
pub const PERIODS: [(&str, i64); 4] = [("7d", 7), ("30d", 30), ("60d", 60), ("90d", 90)];

/// The recent activity the summary shows.
pub const SUMMARY_ACTIVITY: i64 = 10;

/// The `period` of `raw` (its last value) with its days.
///
/// ```
/// use campus::college::home::period;
/// assert_eq!(period(Some("period=7d")), ("7d", 7));
/// assert_eq!(period(Some("period=7d&period=90d")), ("90d", 90));
/// assert_eq!((period(Some("period=1y")), period(None)), (("30d", 30), ("30d", 30)));
/// ```
pub fn period(raw: Option<&str>) -> (&'static str, i64) {
    let asked = query_last(raw, "period");
    PERIODS.into_iter().find(|(key, _)| Some(*key) == asked.as_deref()).unwrap_or(("30d", 30))
}

/// The `delta_type` of a delta.
///
/// ```
/// use campus::college::home::delta_type;
/// assert_eq!((delta_type(3), delta_type(-1), delta_type(0)), ("increase", "decrease", "neutral"));
/// ```
pub fn delta_type(delta: i64) -> &'static str {
    match delta.signum() {
        1 => "increase",
        -1 => "decrease",
        _ => "neutral",
    }
}

/// One stat card.
pub fn card(key: &str, label: &str, value: &Value, delta: i64, period: &str) -> Value {
    json!({ "key": key, "label": label, "value": value, "delta": delta, "delta_type": delta_type(delta), "period": period })
}

/// The four cards, in Django's order and labels.
///
/// ```
/// use campus::college::campus::Figures;
/// use campus::college::home::stat_cards;
/// let f = Figures { members: 9, karma: 500, active: 3, active_before: 5, earned: 40, earned_recent: 0 };
/// let cards = stat_cards(&f, 2, Some(7), "7d");
/// assert_eq!(cards[0].to_string(), r#"{"key":"active_members","label":"Active members","value":3,"delta":-2,"delta_type":"decrease","period":"7d"}"#);
/// assert_eq!((cards[1]["value"].as_i64(), cards[1]["delta"].as_i64()), (Some(500), Some(40)));
/// assert_eq!((cards[2]["value"].as_i64(), cards[2]["delta_type"].as_str()), (Some(2), Some("neutral")));
/// assert_eq!((cards[3]["key"].as_str(), cards[3]["value"].as_i64()), (Some("rank"), Some(7)));
/// ```
pub fn stat_cards(f: &Figures, circles: i64, rank: Option<i64>, period: &str) -> Vec<Value> {
    vec![
        card("active_members", "Active members", &json!(f.active), f.active - f.active_before, period),
        card("total_karma", "Karma", &json!(f.karma), f.earned, period),
        card("active_circles", "Circles", &json!(circles), 0, period),
        card("rank", "Campus rank", &json!(rank), 0, period),
    ]
}

/// Python's `round(x, 2)`: the nearest hundredth of the exact value, ties to even.
///
/// ```
/// use campus::college::home::round2;
/// assert_eq!((round2(100.0 / 3.0), round2(200.0 / 3.0), round2(0.125), round2(50.0)), (33.33, 66.67, 0.12, 50.0));
/// ```
pub fn round2(x: f64) -> f64 {
    format!("{x:.2}").parse().unwrap_or(x)
}

/// A stage's `percentage` of `max`: `round(count / max * 100, 2)`, or the integer 0 when `max` is 0.
///
/// ```
/// use campus::college::home::percentage;
/// assert_eq!((percentage(1, 3).to_string(), percentage(3, 3).to_string()), ("33.33".into(), "100.0".into()));
/// assert_eq!((percentage(0, 4).to_string(), percentage(0, 0).to_string()), ("0.0".into(), "0".into()));
/// ```
pub fn percentage(count: i64, max: i64) -> Value {
    if max == 0 { json!(0) } else { json!(round2(count as f64 / max as f64 * 100.0)) }
}

/// The funnel's counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromRow)]
pub struct Funnel {
    /// Active accounts with any link to the college.
    pub registered: i64,
    /// Its members.
    pub onboarded: i64,
    /// Members with an approved karma log in the last 30 days.
    pub active: i64,
    /// Members at level 2 or above.
    pub level_2_plus: i64,
    /// Members leading a learning circle of the college.
    pub circle_lead: i64,
}

/// The funnel query, with `{}` for the member filter: the college, the active window's start and the
/// college again are bound first.
pub const FUNNEL: &str = concat!(
    "SELECT (SELECT COUNT(DISTINCT u.id) FROM user_organization_link r JOIN `user` u ON u.id = r.user_id ",
    "WHERE r.org_id = ? AND ",
    platform::active_user!(),
    ") AS registered, CAST(COUNT(*) AS SIGNED) AS onboarded, ",
    "CAST(COALESCE(SUM(EXISTS (SELECT 1 ",
    super::campus::approved!(),
    ")), 0) AS SIGNED) AS active, ",
    "CAST(COALESCE(SUM(lv.level_order >= 2), 0) AS SIGNED) AS level_2_plus, ",
    "CAST(COALESCE(SUM(EXISTS (SELECT 1 FROM user_circle_link c JOIN learning_circle lc ON lc.id = c.circle_id ",
    "WHERE c.user_id = u.id AND lc.org_id = ? AND c.`lead` = 1 AND c.accepted = 1)), 0) AS SIGNED) AS circle_lead ",
    "FROM `user` u LEFT JOIN user_lvl_link ul ON ul.user_id = u.id LEFT JOIN level lv ON lv.id = ul.level_id WHERE "
);

impl Funnel {
    /// The counts of `college`, members active since `since`.
    ///
    /// # Errors
    /// A failed query.
    pub async fn load(pool: &MySqlPool, college: &str, since: chrono::NaiveDateTime) -> sqlx::Result<Self> {
        let members = Scope::College(college.to_owned()).members();
        let sql = format!("{FUNNEL}{}", members.sql());
        let q = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(college).bind(since).bind(college);
        platform::bind_args!(q, members.args().iter().cloned()).fetch_one(pool).await
    }

    /// `{max, stages}`, `max` being the registered count.
    ///
    /// ```
    /// use campus::college::home::Funnel;
    /// let f = Funnel { registered: 4, onboarded: 2, active: 1, level_2_plus: 0, circle_lead: 1 };
    /// let body = f.body();
    /// assert_eq!(body["max"], 4);
    /// assert_eq!(body["stages"][1].to_string(), r#"{"key":"onboarded","label":"Onboarded","count":2,"percentage":50.0}"#);
    /// let keys: Vec<&str> = body["stages"].as_array().unwrap().iter().map(|s| s["key"].as_str().unwrap()).collect();
    /// assert_eq!(keys, ["registered", "onboarded", "active", "level_2_plus", "circle_lead"]);
    /// ```
    pub fn body(&self) -> Value {
        let max = self.registered;
        let stage = |key: &str, label: &str, count: i64| json!({ "key": key, "label": label, "count": count, "percentage": percentage(count, max) });
        json!({
            "max": max,
            "stages": [
                stage("registered", "Registered", self.registered),
                stage("onboarded", "Onboarded", self.onboarded),
                stage("active", "Active", self.active),
                stage("level_2_plus", "Level 2+", self.level_2_plus),
                stage("circle_lead", "Circle Lead", self.circle_lead),
            ],
        })
    }
}

/// The caller's college for a home page, or the 404.
async fn home_college(st: &CampusState, user: &AuthUser) -> ApiResult<String> {
    college_of(st, user).await?.ok_or_else(not_linked)
}

/// `GET home-summary/`.
pub async fn summary(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let college = home_college(&st, &user).await?;
    let (label, days) = period(raw.as_deref());
    let now = Utc::now().naive_utc();
    let from = now - Duration::days(days);
    let windows = Windows { from, before: from - Duration::days(days), recent: from };
    let pool = &st.core.pool;
    let (campus, figures, count, funnel, health, recent) = tokio::try_join!(
        Campus::load(pool, &college),
        campus::figures(pool, &college, windows),
        circles::count(pool, &college),
        Funnel::load(pool, &college, super::active_since(now)),
        circles::health_rows(pool, &college, from),
        circles::recent_rows(&st, &college, SUMMARY_ACTIVITY),
    )?;
    let campus = campus.ok_or_else(not_linked)?;
    let body = json!({
        "campus": {
            "org_id": campus.id,
            "college_name": campus.title,
            "campus_code": campus.code,
            "campus_zone": campus.zone,
        },
        "stat_cards": stat_cards(&figures, count, campus.rank(), label),
        "member_funnel": funnel.body(),
        "circle_health": health,
        "recent_activity": recent,
    });
    Ok(envelope::ok_with(&Message::general("Campus dashboard summary fetched successfully"), &body))
}

/// `GET member-funnel/`.
pub async fn funnel(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let college = home_college(&st, &user).await?;
    let since = super::active_since(Utc::now().naive_utc());
    let funnel = Funnel::load(&st.core.pool, &college, since).await?;
    Ok(envelope::ok_with(&Message::general("Campus member funnel fetched successfully"), &funnel.body()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_funnel_binds_two_values_before_and_one_between() {
        assert_eq!(FUNNEL.matches('?').count(), 3);
        assert!(FUNNEL.contains("c.`lead` = 1 AND c.accepted = 1"), "{FUNNEL}");
        assert!(FUNNEL.contains("lv.level_order >= 2"));
    }

    #[test]
    fn an_empty_funnel_has_integer_zeros() {
        let f = Funnel { registered: 0, onboarded: 0, active: 0, level_2_plus: 0, circle_lead: 0 };
        let body = f.body();
        assert_eq!(body["max"], 0);
        assert!(body["stages"].as_array().unwrap().iter().all(|s| s["percentage"] == json!(0)));
    }

    #[test]
    fn every_period_is_its_days() {
        for (key, days) in PERIODS {
            assert_eq!(period(Some(&format!("period={key}"))), (key, days));
        }
    }
}
