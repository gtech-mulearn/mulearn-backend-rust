//! Which colleges, and which members, a campus page covers.
//!
//! Ports Django's `get_user_college_link` (`api/dashboard/zonal/dash_zonal_helper.py`, its byte-identical
//! district copy, and the campus variant in `api/dashboard/campus/dash_campus_helper.py`) and replaces the
//! four meanings of "member" the zonal and district pages mixed (W3-ZD-4, W3-ZD-11).
//!
//! - **The caller's college** is their newest *verified* College link,
//!   [`users::org_verify::campus_college`] (W3-ZD-12). [`home`] adds that college's district and zone in
//!   one JOIN.
//! - **An Enabler's campuses** are the colleges of *every* verified College link they hold,
//!   [`Scope::Assigned`] (owner default E-Q2, W3-ENH-4); unverified links grant nothing.
//! - **A member** of a [`Scope`] is an active account (`platform::active_user!`) with a verified link to a
//!   College in the scope, counted once however many such links it has. Every card, list, rank, chart and
//!   CSV of this crate reads members through [`Scope::members`] (a term over `user u`) or [`pairs`] (a
//!   member per group), and both are built from [`MEMBER_LINKS`] and [`Scope::member_links`].
//!
//! - **A campus mentor** of a college holds an active `CAMPUS_MENTOR` grant for it from an approved mentor
//!   application ([`campus_mentor`]): Django's `is_approved_campus_mentor`, which admits them to the campus
//!   staff pages of their own college.
//!
//! Organisation types are compared in SQL, as Django compared them: the collation folds case and accents.

pub mod ranks;
pub mod roster;
pub mod totals;

use platform::sql::{Arg, Where};
use sqlx::{FromRow, MySqlConnection};

/// The colleges `mo` with their district `md`, as SQL text for `concat!` (see [`COLLEGES`]).
macro_rules! colleges_from {
    () => {
        "organization mo LEFT JOIN district md ON md.id = mo.district_id"
    };
}
pub(crate) use colleges_from;

/// Verified-or-not College links `m` of users `u`, with the college `mo` and its district `md`, as SQL text
/// for `concat!` (see [`MEMBER_LINKS`]).
macro_rules! member_links_from {
    () => {
        concat!(
            "user_organization_link m JOIN (",
            $crate::scope::colleges_from!(),
            ") ON mo.id = m.org_id JOIN `user` u ON u.id = m.user_id"
        )
    };
}

/// Organisations `mo` with their district `md` (`LEFT JOIN`: a college without a district is still a college).
pub const COLLEGES: &str = colleges_from!();

/// Organisation links `m` with the organisation `mo`, its district `md` and the user `u`; what
/// [`Scope::member_links`] filters.
///
/// ```
/// assert!(campus::scope::MEMBER_LINKS.starts_with("user_organization_link m JOIN (organization mo"));
/// ```
pub const MEMBER_LINKS: &str = member_links_from!();

/// The colleges a page covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Every college on the platform.
    Platform,
    /// One college (`organization.id`).
    College(String),
    /// The colleges of one district (`district.id`).
    District(String),
    /// The colleges of one zone, through their districts (`zone.id`).
    Zone(String),
    /// The colleges one user (`user.id`) holds a verified link to: an Enabler's campuses.
    Assigned(String),
}

/// The term of [`Scope::Assigned`]: the organisations of the user's verified links (the College type is
/// [`Scope::colleges`]' own term).
pub const ASSIGNED: &str =
    "mo.id IN (SELECT ea.org_id FROM user_organization_link ea WHERE ea.user_id = ? AND ea.verified = 1)";

impl Scope {
    /// The term that narrows [`COLLEGES`] rows to the scope, and its value.
    fn term(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::Platform => None,
            Self::College(id) => Some(("mo.id = ?", id)),
            Self::District(id) => Some(("mo.district_id = ?", id)),
            Self::Zone(id) => Some(("md.zone_id = ?", id)),
            Self::Assigned(user) => Some((ASSIGNED, user)),
        }
    }

    /// The colleges of the scope, over [`COLLEGES`] (`mo`, `md`).
    ///
    /// ```
    /// use campus::scope::Scope;
    /// use platform::sql::Arg;
    /// let w = Scope::Zone("z".into()).colleges();
    /// assert_eq!(w.sql(), "mo.org_type = 'College' AND md.zone_id = ?");
    /// assert_eq!(w.args(), &[Arg::Str("z".into())]);
    /// assert_eq!(Scope::Platform.colleges().sql(), "mo.org_type = 'College'");
    /// ```
    pub fn colleges(&self) -> Where {
        let mut w = Where::default();
        w.and("mo.org_type = 'College'", []);
        if let Some((term, id)) = self.term() {
            w.and(term, [Arg::Str(id.to_owned())]);
        }
        w
    }

    /// The links that make their users members, over [`MEMBER_LINKS`]: verified links to the scope's
    /// colleges, of active accounts. A user may hold several; [`Self::members`] and [`pairs`] count them once.
    ///
    /// ```
    /// use campus::scope::Scope;
    /// let w = Scope::District("d".into()).member_links();
    /// assert_eq!(
    ///     w.sql(),
    ///     "mo.org_type = 'College' AND mo.district_id = ? AND m.verified = 1 \
    ///      AND COALESCE(u.suspended_at, u.suspended_by) IS NULL"
    /// );
    /// ```
    pub fn member_links(&self) -> Where {
        let mut w = self.colleges();
        w.and("m.verified = 1", []).and(platform::db::ACTIVE, []);
        w
    }

    /// The members, as a term over a query's `user u`: each user once.
    ///
    /// ```
    /// use campus::scope::{MEMBER_LINKS, Scope};
    /// let w = Scope::College("c".into()).members();
    /// let inner = Scope::College("c".into()).member_links();
    /// assert_eq!(w.sql(), format!("u.id IN (SELECT u.id FROM {MEMBER_LINKS} WHERE {})", inner.sql()));
    /// assert_eq!(w.args(), inner.args());
    /// ```
    pub fn members(&self) -> Where {
        let links = self.member_links();
        let mut w = Where::default();
        w.and(format!("u.id IN (SELECT u.id FROM {MEMBER_LINKS} WHERE {})", links.sql()), links.args().iter().cloned());
        w
    }
}

/// Every `(group, member)` pair of `links` (a [`Scope::member_links`] filter, maybe narrowed further), each
/// pair once, as `gid` and `uid`. `key` is a column of `m`, `mo` or `md` written in code.
///
/// ```
/// use campus::scope::{MEMBER_LINKS, Scope, pairs};
/// let links = Scope::Zone("z".into()).member_links();
/// assert_eq!(
///     pairs("mo.district_id", &links),
///     format!("SELECT DISTINCT mo.district_id AS gid, u.id AS uid FROM {MEMBER_LINKS} WHERE {}", links.sql())
/// );
/// ```
pub fn pairs(key: &str, links: &Where) -> String {
    format!("SELECT DISTINCT {key} AS gid, u.id AS uid FROM {MEMBER_LINKS} WHERE {}", links.sql())
}

/// The caller's verified college with its district and zone.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Home {
    /// The college (`organization.id`).
    pub college: String,
    /// Its district's id.
    pub district_id: String,
    /// Its district's name.
    pub district: String,
    /// Its zone's id.
    pub zone_id: String,
    /// Its zone's name.
    pub zone: String,
}

/// The caller's [`Home`]: their newest verified College link ([`users::org_verify::campus_college`]) and,
/// in one JOIN, its district and zone. `None` without a verified College link, or for a college that has
/// no district (Django failed with a 500 there).
///
/// # Errors
/// A failed query.
pub async fn home(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<Home>> {
    let Some(college) = users::org_verify::campus_college(conn, user_id).await? else { return Ok(None) };
    sqlx::query_as(
        "SELECT o.id AS college, d.id AS district_id, d.name AS district, z.id AS zone_id, z.name AS zone
           FROM organization o JOIN district d ON d.id = o.district_id JOIN zone z ON z.id = d.zone_id
          WHERE o.id = ?",
    )
    .bind(college)
    .fetch_optional(conn)
    .await
}

/// The test of [`campus_mentor`]: the user's active `CAMPUS_MENTOR` grant for the college, from an approved
/// application (`get_mentor_scopes`; the status and the scope type are compared in SQL, as Django's ORM did).
///
/// ```
/// assert!(campus::scope::CAMPUS_MENTOR.contains("a.status = 'APPROVED' AND g.is_active = 1"));
/// ```
pub const CAMPUS_MENTOR: &str = "SELECT EXISTS (SELECT 1 FROM mentor_scope_grant g JOIN mentor_application a \
     ON a.id = g.application_id WHERE a.user_id = ? AND a.status = 'APPROVED' AND g.is_active = 1 \
     AND g.scope_type = 'CAMPUS_MENTOR' AND g.scope_id = ?)";

/// Whether `user_id` is an approved campus mentor of `college` ([`CAMPUS_MENTOR`]).
///
/// # Errors
/// A failed query.
pub async fn campus_mentor(conn: &mut MySqlConnection, user_id: &str, college: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(CAMPUS_MENTOR).bind(user_id).bind(college).fetch_one(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scope_names_its_own_column() {
        let cases = [
            (Scope::College("x".into()), "mo.id = ?"),
            (Scope::District("x".into()), "mo.district_id = ?"),
            (Scope::Zone("x".into()), "md.zone_id = ?"),
            (Scope::Assigned("x".into()), ASSIGNED),
        ];
        for (scope, term) in cases {
            let w = scope.colleges();
            assert_eq!(w.terms(), ["mo.org_type = 'College'", term], "{scope:?}");
            assert_eq!(w.args(), &[Arg::Str("x".into())]);
        }
        assert_eq!(Scope::Platform.colleges().args(), []);
    }

    #[test]
    fn members_are_verified_active_and_counted_once() {
        let w = Scope::Platform.members();
        let sql = w.sql();
        assert!(sql.starts_with("u.id IN (SELECT u.id FROM "), "{sql}");
        assert!(sql.contains("m.verified = 1") && sql.contains(platform::db::ACTIVE), "{sql}");
        assert!(pairs("md.zone_id", &Scope::Platform.member_links()).starts_with("SELECT DISTINCT "));
    }

    #[test]
    fn an_enablers_campuses_are_their_verified_links() {
        assert!(ASSIGNED.contains("ea.user_id = ? AND ea.verified = 1"), "{ASSIGNED}");
        let w = Scope::Assigned("me".into()).colleges();
        assert_eq!(w.sql(), format!("mo.org_type = 'College' AND {ASSIGNED}"));
        assert_eq!(w.args(), &[Arg::Str("me".into())]);
    }

    #[test]
    fn a_campus_mentor_holds_a_grant_for_that_college() {
        for term in ["a.user_id = ?", "g.scope_type = 'CAMPUS_MENTOR'", "g.scope_id = ?", "g.is_active = 1"] {
            assert!(CAMPUS_MENTOR.contains(term), "{term}");
        }
        assert_eq!(CAMPUS_MENTOR.matches('?').count(), 2);
    }

    #[test]
    fn the_link_join_reuses_the_college_join() {
        assert!(MEMBER_LINKS.contains(COLLEGES));
        assert!(MEMBER_LINKS.ends_with("JOIN `user` u ON u.id = m.user_id"));
    }
}
