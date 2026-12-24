//! What several campus pages say about one college: its row with zone and rank ([`Campus`]), and its
//! members' figures in one aggregate ([`Figures`]).
//!
//! The rank is Django's `get_college_karma_rank`: the place among colleges with members by the cached
//! totals (`cached_total_karma`, `cached_member_count`, refreshed by the scheduler), older colleges first
//! on a tie, and `null` for a college without members. The figures count members
//! ([`Scope::members`]): Django counted links, so a member with two verified links counted twice, and
//! "active" meant a wallet change (W3-CMP-10).

use chrono::NaiveDateTime;
use platform::sql::Arg;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::scope::Scope;

/// A college with its zone and its rank inputs.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Campus {
    /// `organization.id`.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its code.
    pub code: String,
    /// Its zone's name, when it has a district in a zone.
    pub zone: Option<String>,
    /// Whether it has a district in a zone (DRF leaves `campus_zone` out otherwise).
    pub zoned: bool,
    /// `cached_member_count`.
    pub cached_members: i64,
    /// Colleges with members ahead of it by the cached totals.
    pub ahead: i64,
}

/// The query of [`Campus::load`].
pub const CAMPUS: &str = "SELECT o.id, o.title, o.code, z.name AS zone, z.id IS NOT NULL AS zoned, \
     CAST(o.cached_member_count AS SIGNED) AS cached_members, \
     (SELECT COUNT(*) FROM organization a WHERE a.org_type = 'College' AND a.cached_member_count > 0 \
        AND (a.cached_total_karma > o.cached_total_karma \
             OR (a.cached_total_karma = o.cached_total_karma AND a.created_at < o.created_at))) AS ahead \
     FROM organization o LEFT JOIN district d ON d.id = o.district_id LEFT JOIN zone z ON z.id = d.zone_id \
     WHERE o.id = ?";

impl Campus {
    /// The college `id`.
    ///
    /// # Errors
    /// A failed query.
    pub async fn load(pool: &MySqlPool, id: &str) -> sqlx::Result<Option<Self>> {
        sqlx::query_as(CAMPUS).bind(id).fetch_optional(pool).await
    }

    /// Its rank: 1 + the colleges ahead, `None` without members.
    ///
    /// ```
    /// use campus::college::campus::Campus;
    /// let c = Campus { id: "c".into(), title: "T".into(), code: "C".into(), zone: None, zoned: false, cached_members: 3, ahead: 4 };
    /// assert_eq!(c.rank(), Some(5));
    /// assert_eq!(Campus { cached_members: 0, ..c }.rank(), None);
    /// ```
    pub fn rank(&self) -> Option<i64> {
        (self.cached_members != 0).then_some(self.ahead + 1)
    }

    /// `{org_id, college_name, campus_code[, campus_zone]}`: the head of the details pages, `campus_zone`
    /// left out when the college has no zone (a DRF `ReadOnlyField` over a missing relation).
    ///
    /// ```
    /// use campus::college::campus::Campus;
    /// let c = Campus { id: "c".into(), title: "T".into(), code: "C".into(), zone: Some("South".into()), zoned: true, cached_members: 0, ahead: 0 };
    /// assert_eq!(serde_json::Value::Object(c.head()).to_string(), r#"{"org_id":"c","college_name":"T","campus_code":"C","campus_zone":"South"}"#);
    /// let bare = Campus { zone: None, zoned: false, ..c };
    /// assert_eq!(serde_json::Value::Object(bare.head()).to_string(), r#"{"org_id":"c","college_name":"T","campus_code":"C"}"#);
    /// ```
    pub fn head(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("org_id".into(), json!(self.id));
        m.insert("college_name".into(), json!(self.title));
        m.insert("campus_code".into(), json!(self.code));
        if self.zoned {
            m.insert("campus_zone".into(), json!(self.zone));
        }
        m
    }
}

/// The windows the figures read: "active" since `from`, the window before it (`before..from`), and karma
/// earned since `from` and since `recent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Windows {
    /// Start of the current window.
    pub from: NaiveDateTime,
    /// Start of the window before it.
    pub before: NaiveDateTime,
    /// Start of the short window (karma in the last 7 days).
    pub recent: NaiveDateTime,
}

/// A college's member figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromRow)]
pub struct Figures {
    /// Members, each once.
    pub members: i64,
    /// Their wallets' karma; 0 without any.
    pub karma: i64,
    /// Members with an approved karma log since `from`.
    pub active: i64,
    /// Members with an approved karma log in `before..from`.
    pub active_before: i64,
    /// Approved karma of members since `from`.
    pub earned: i64,
    /// Approved karma of members since `recent`.
    pub earned_recent: i64,
}

/// An approved karma log of the member `u` from `?`, as SQL text for `concat!`.
macro_rules! approved {
    () => {
        "FROM karma_activity_log k WHERE k.user_id = u.id AND k.appraiser_approved = 1 AND k.created_at >= ?"
    };
}
pub(crate) use approved;

/// The aggregate of [`figures`], with `{}` for the member filter.
pub const FIGURES: &str = concat!(
    "SELECT CAST(COUNT(*) AS SIGNED) AS members, CAST(COALESCE(SUM(w.karma), 0) AS SIGNED) AS karma, ",
    "CAST(COALESCE(SUM(EXISTS (SELECT 1 ",
    approved!(),
    ")), 0) AS SIGNED) AS active, ",
    "CAST(COALESCE(SUM(EXISTS (SELECT 1 ",
    approved!(),
    " AND k.created_at < ?)), 0) AS SIGNED) AS active_before, ",
    "CAST(COALESCE(SUM((SELECT SUM(k.karma) ",
    approved!(),
    ")), 0) AS SIGNED) AS earned, ",
    "CAST(COALESCE(SUM((SELECT SUM(k.karma) ",
    approved!(),
    ")), 0) AS SIGNED) AS earned_recent ",
    "FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id WHERE "
);

/// The values bound before the member filter, in [`FIGURES`] order.
///
/// ```
/// use campus::college::campus::{Windows, window_args};
/// use platform::sql::Arg;
/// let t = |d| chrono::NaiveDate::from_ymd_opt(2026, 12, d).unwrap().and_hms_opt(0, 0, 0).unwrap();
/// let w = Windows { from: t(10), before: t(5), recent: t(20) };
/// assert_eq!(window_args(w), [Arg::Time(t(10)), Arg::Time(t(5)), Arg::Time(t(10)), Arg::Time(t(10)), Arg::Time(t(20))]);
/// ```
pub fn window_args(w: Windows) -> [Arg; 5] {
    [Arg::Time(w.from), Arg::Time(w.before), Arg::Time(w.from), Arg::Time(w.from), Arg::Time(w.recent)]
}

/// The [`Figures`] of `college` over `windows`, in one query.
///
/// # Errors
/// A failed query.
pub async fn figures(pool: &MySqlPool, college: &str, windows: Windows) -> sqlx::Result<Figures> {
    let members = Scope::College(college.to_owned()).members();
    let sql = format!("{FIGURES}{}", members.sql());
    let args = window_args(windows).into_iter().chain(members.args().iter().cloned());
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args).fetch_one(pool).await
}

/// A member's held Campus Lead, Lead Enabler or execom role link (verified, active, not revoked: Django
/// also showed pending requests, W3-CMP-8).
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Office {
    /// The role link.
    pub id: String,
    /// The member.
    pub user_id: String,
    /// Their name.
    pub full_name: String,
    /// Their μID.
    pub muid: String,
    /// The role's title as stored.
    pub title: String,
    /// The title is Campus Lead (compared in SQL, as Django's ORM compared it).
    pub is_lead: bool,
    /// The title is Lead Enabler.
    pub is_enabler: bool,
    /// The role is an execom role.
    pub is_execom: bool,
}

/// The office query, with `{}` for the member filter: the two titles are bound first, twice.
pub const OFFICES: &str = concat!(
    "SELECT rl.id, rl.user_id, u.full_name, u.muid, r.title, r.title = ? AS is_lead, r.title = ? AS is_enabler, ",
    "r.is_execom_role = 1 AS is_execom FROM user_role_link rl JOIN role r ON r.id = rl.role_id ",
    "JOIN `user` u ON u.id = rl.user_id WHERE (r.title IN (?, ?) OR r.is_execom_role = 1) AND ",
    platform::held_link!("rl"),
    " AND "
);

/// The held offices of `college`'s members, by link id (Django's `.first()` and list order).
///
/// # Errors
/// A failed query.
pub async fn offices(pool: &MySqlPool, college: &str) -> sqlx::Result<Vec<Office>> {
    let members = Scope::College(college.to_owned()).members();
    let sql = format!("{OFFICES}{} ORDER BY rl.id", members.sql());
    let (lead, enabler) = (platform::permission::role::CAMPUS_LEAD, platform::permission::role::LEAD_ENABLER);
    let q = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(lead).bind(enabler).bind(lead).bind(enabler);
    platform::bind_args!(q, members.args().iter().cloned()).fetch_all(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_aggregate_binds_its_windows_in_order() {
        assert_eq!(FIGURES.matches('?').count(), window_args(Windows::at_zero()).len());
        assert!(FIGURES.contains("k.created_at >= ? AND k.created_at < ?"), "{FIGURES}");
        assert!(FIGURES.ends_with("WHERE "));
        assert!(CAMPUS.contains("a.cached_member_count > 0") && CAMPUS.ends_with("WHERE o.id = ?"));
        assert_eq!(OFFICES.matches('?').count(), 4);
        assert!(OFFICES.contains("rl.verified = 1 AND rl.is_active = 1 AND rl.revoked_at IS NULL"), "{OFFICES}");
    }

    impl Windows {
        fn at_zero() -> Self {
            let t = NaiveDateTime::default();
            Self { from: t, before: t, recent: t }
        }
    }
}
