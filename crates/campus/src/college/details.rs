//! `GET campus-details/`: Django's `CampusDetailsAPI` with `CampusDetailsSerializer`, for staff of their
//! own college.
//!
//! `{org_id, college_name, campus_code[, campus_zone], campus_level, total_karma, total_members,
//! active_members, rank, lead{campus_lead, enabler}, karma_last_7_days, karma_last_30_days,
//! active_ig_count, social_links}`, its parts read at the same time:
//! - the figures count members ([`super::campus::figures`]); `active_members` have an approved karma log in
//!   the last 30 days (Django: a wallet change in 26 weeks, W3-CMP-10);
//! - `lead` names the first held Campus Lead and Lead Enabler links of members by link id (Django also took
//!   pending requests, W3-CMP-8);
//! - `campus_level` is the college's first `college` row's level, `active_ig_count` its active IG chapters
//!   and `social_links` its links, oldest first ([`site::campus::parts::social_links`]).

use axum::extract::State;
use axum::response::Response;
use chrono::{Duration, Utc};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::campus::{self, Campus, Figures, Office, Windows};
use super::{active_since, not_linked, staff_college};
use crate::CampusState;

/// The college's level and active IG chapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromRow)]
pub struct Extras {
    /// The level of its first `college` row.
    pub level: Option<i32>,
    /// Its active IG chapters.
    pub chapters: i64,
}

/// The [`Extras`] query: the college, twice.
pub const EXTRAS: &str = "SELECT (SELECT c.level FROM college c WHERE c.org_id = ? ORDER BY c.id LIMIT 1) AS level, \
     (SELECT COUNT(*) FROM campus_ig_chapter g WHERE g.org_id = ? AND g.is_active = 1) AS chapters";

impl Extras {
    /// The extras of `college`.
    ///
    /// # Errors
    /// A failed query.
    pub async fn load(pool: &MySqlPool, college: &str) -> sqlx::Result<Self> {
        sqlx::query_as(EXTRAS).bind(college).bind(college).fetch_one(pool).await
    }
}

/// `{campus_lead, enabler}`: the first Campus Lead's and Lead Enabler's names among `offices`.
///
/// ```
/// use campus::college::campus::Office;
/// use campus::college::details::lead;
/// let o = |id: &str, name: &str, is_lead, is_enabler| Office {
///     id: id.into(), user_id: id.into(), full_name: name.into(), muid: id.into(), title: "t".into(), is_lead, is_enabler, is_execom: true,
/// };
/// let offices = [o("1", "Treasurer", false, false), o("2", "Asha", true, false), o("3", "Binu", false, true), o("4", "Chitra", true, false)];
/// assert_eq!(lead(&offices).to_string(), r#"{"campus_lead":"Asha","enabler":"Binu"}"#);
/// assert_eq!(lead(&[]).to_string(), r#"{"campus_lead":null,"enabler":null}"#);
/// ```
pub fn lead(offices: &[Office]) -> Value {
    let first = |pick: fn(&Office) -> bool| offices.iter().find(|o| pick(o)).map(|o| o.full_name.as_str());
    json!({ "campus_lead": first(|o| o.is_lead), "enabler": first(|o| o.is_enabler) })
}

/// The answer, in Django's keys and order.
pub fn body(c: &Campus, f: &Figures, x: &Extras, offices: &[Office], social: &[Value]) -> Value {
    let mut m = c.head();
    for (k, v) in [
        ("campus_level", json!(x.level)),
        ("total_karma", json!(f.karma)),
        ("total_members", json!(f.members)),
        ("active_members", json!(f.active)),
        ("rank", json!(c.rank())),
        ("lead", lead(offices)),
        ("karma_last_7_days", json!(f.earned_recent)),
        ("karma_last_30_days", json!(f.earned)),
        ("active_ig_count", json!(x.chapters)),
        ("social_links", json!(social)),
    ] {
        m.insert(k.into(), v);
    }
    Value::Object(m)
}

/// `GET campus-details/`.
pub async fn read(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let college = staff_college(&st, &user).await?;
    let now = Utc::now().naive_utc();
    let from = active_since(now);
    let windows = Windows { from, before: from, recent: now - Duration::days(7) };
    let pool = &st.core.pool;
    let (row, figures, extras, offices, social) = tokio::try_join!(
        Campus::load(pool, &college),
        campus::figures(pool, &college, windows),
        Extras::load(pool, &college),
        campus::offices(pool, &college),
        site::campus::parts::social_links(pool, &college),
    )?;
    let row = row.ok_or_else(not_linked)?;
    Ok(envelope::ok(&body(&row, &figures, &extras, &offices, &social)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_keeps_djangos_order() {
        let c = Campus {
            id: "c".into(),
            title: "T".into(),
            code: "C".into(),
            zone: None,
            zoned: false,
            cached_members: 2,
            ahead: 0,
        };
        let f = Figures { members: 2, karma: 90, active: 1, active_before: 0, earned: 30, earned_recent: 10 };
        let x = Extras { level: Some(3), chapters: 1 };
        let got = body(&c, &f, &x, &[], &[]);
        let keys: Vec<&str> = got.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "org_id",
                "college_name",
                "campus_code",
                "campus_level",
                "total_karma",
                "total_members",
                "active_members",
                "rank",
                "lead",
                "karma_last_7_days",
                "karma_last_30_days",
                "active_ig_count",
                "social_links"
            ]
        );
        assert_eq!((got["karma_last_7_days"].as_i64(), got["karma_last_30_days"].as_i64()), (Some(10), Some(30)));
        assert_eq!((got["rank"].as_i64(), got["campus_level"].as_i64()), (Some(1), Some(3)));
        assert_eq!(EXTRAS.matches('?').count(), 2);
    }
}
