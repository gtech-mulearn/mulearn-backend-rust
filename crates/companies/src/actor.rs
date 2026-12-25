//! Which company a caller acts for (Django `get_verified_company_for_mentor`,
//! api/dashboard/mentor/dash_mentor_helper.py, and `is_company_owner_or_admin`,
//! company_views.py).
//!
//! A user acts for a **verified** company they own, hold an accepted
//! co-admin link to, or hold a `COMPANY_MENTOR` grant on (through its
//! organisation). Django took one such company with an unordered `.first()`
//! (W4-COM-2). Here the candidates are ordered:
//!
//! 1. the company the caller owns;
//! 2. accepted co-admin links, newest answer first;
//! 3. active `COMPANY_MENTOR` grants of an approved application, newest
//!    first, those of an active mentor before an inactive one.
//!
//! A `company_id` query parameter picks one company of that set; one outside
//! it finds nothing. Every company-staff route resolves its caller here once,
//! then asks [`Actor`] what the caller may do.

use platform::envelope::{ApiError, ApiResult};
use platform::pagination::query_last;
use platform::py;
use sqlx::MySqlConnection;

/// The query parameter that picks one of the caller's companies.
pub const PARAM: &str = "company_id";

/// The refusal of every staff route to a mentor whose mentor account is
/// inactive (Django's text from job POST; owner ruling Q1 extends it).
pub const MENTOR_INACTIVE: &str = "Your mentor account is deactivated. Please contact an administrator.";

/// The refusal of an owner or co-admin action to a mentor (owner ruling Q1).
pub const MANAGERS_ONLY: &str = "Only the company owner or a co-admin can do this.";

/// The caller's tie to the company.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// `company.company_user_id`.
    Owner,
    /// An accepted `company_admin_link`.
    CoAdmin,
    /// A `COMPANY_MENTOR` grant, with an active `user_mentor` profile.
    Mentor,
    /// A grant whose mentor profile is missing or deactivated: no powers
    /// (owner ruling Q1), but still the company's staff when they apply to
    /// its jobs.
    InactiveMentor,
}

impl Standing {
    /// The rank the SQL gives each standing.
    ///
    /// ```
    /// use companies::actor::Standing;
    /// assert_eq!(Standing::from_rank(0), Standing::Owner);
    /// assert_eq!(Standing::from_rank(2), Standing::Mentor);
    /// assert_eq!(Standing::from_rank(9), Standing::InactiveMentor);
    /// ```
    pub fn from_rank(rank: i64) -> Self {
        match rank {
            0 => Self::Owner,
            1 => Self::CoAdmin,
            2 => Self::Mentor,
            _ => Self::InactiveMentor,
        }
    }
}

/// The company a caller acts for.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Company {
    /// `company.id`.
    pub id: String,
    /// `company.name`.
    pub name: String,
    /// `company.slug`.
    pub slug: String,
    /// `company.company_user_id`: the owner.
    pub owner_id: String,
    /// `company.org_id`.
    pub org_id: Option<String>,
}

/// A caller and the company they act for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    /// The company.
    pub company: Company,
    /// How the caller is tied to it.
    pub standing: Standing,
}

impl Actor {
    /// The owner or an accepted co-admin: approvals, decisions, deletes.
    pub fn manages(&self) -> bool {
        matches!(self.standing, Standing::Owner | Standing::CoAdmin)
    }

    /// The owner: profile edits, delegates, deactivation.
    pub fn owns(&self) -> bool {
        self.standing == Standing::Owner
    }

    /// Anyone but an inactive mentor: the workspace reads.
    pub fn acts(&self) -> bool {
        self.standing != Standing::InactiveMentor
    }

    /// An active mentor (not the owner or a co-admin).
    pub fn is_mentor(&self) -> bool {
        self.standing == Standing::Mentor
    }
}

/// The `company_id` parameter of a query string, trimmed; none when absent
/// or blank.
///
/// ```
/// use companies::actor::wanted;
/// assert_eq!(wanted(Some("page=2&company_id=%20c-1%20")).as_deref(), Some("c-1"));
/// assert_eq!(wanted(Some("company_id=")), None);
/// assert_eq!(wanted(None), None);
/// ```
pub fn wanted(raw_query: Option<&str>) -> Option<String> {
    let value = query_last(raw_query, PARAM)?;
    let trimmed = py::strip(&value);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Candidates, best first. The binds are the user three times, then the
/// wanted company when [`WANTED`] is appended.
const CANDIDATES: &str = "SELECT c.id, c.name, c.slug, c.company_user_id AS owner_id, c.org_id, x.standing
    FROM (
        SELECT id AS company_id, 0 AS standing, NULL AS at, '' AS tie FROM company WHERE company_user_id = ?
        UNION ALL
        SELECT l.company_id, 1, COALESCE(l.responded_at, l.invited_at), l.id FROM company_admin_link l
         WHERE l.user_id = ? AND l.status = 'Accepted'
        UNION ALL
        SELECT gc.id,
               IF(EXISTS (SELECT 1 FROM user_mentor m WHERE m.user_id = a.user_id AND m.is_active = 1), 2, 3),
               g.granted_at, g.id
          FROM mentor_scope_grant g
          JOIN mentor_application a ON a.id = g.application_id
          JOIN company gc ON gc.org_id = g.scope_id
         WHERE a.user_id = ? AND a.status = 'APPROVED' AND g.is_active = 1 AND g.scope_type = 'COMPANY_MENTOR'
    ) x
    JOIN company c ON c.id = x.company_id
    WHERE c.status = 'verified'";

/// The filter on one wanted company.
const WANTED: &str = " AND c.id = ?";

/// The order and the one row kept.
const BEST: &str = " ORDER BY x.standing, x.at DESC, x.tie LIMIT 1";

#[derive(sqlx::FromRow)]
struct Candidate {
    #[sqlx(flatten)]
    company: Company,
    standing: i64,
}

/// The company `user_id` acts for: `wanted` when it is one of theirs, else
/// their best candidate; none when they act for no verified company.
///
/// # Errors
/// A failed query.
pub async fn resolve(conn: &mut MySqlConnection, user_id: &str, wanted: Option<&str>) -> sqlx::Result<Option<Actor>> {
    let sql = format!("{CANDIDATES}{}{BEST}", if wanted.is_some() { WANTED } else { "" });
    let mut q = sqlx::query_as::<_, Candidate>(sqlx::AssertSqlSafe(sql)).bind(user_id).bind(user_id).bind(user_id);
    if let Some(id) = wanted {
        q = q.bind(id);
    }
    let found = q.fetch_optional(conn).await?;
    Ok(found.map(|c| Actor { company: c.company, standing: Standing::from_rank(c.standing) }))
}

/// The organisations of every verified company `user_id` acts for as its
/// owner, an accepted co-admin or an active company mentor (a deactivated
/// mentor acts for none), in id order: the audience of company sessions.
///
/// # Errors
/// A failed query.
pub async fn orgs(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Vec<String>> {
    let sql = format!(
        "SELECT DISTINCT y.org_id FROM ({CANDIDATES}) y WHERE y.org_id IS NOT NULL AND y.standing < 3 ORDER BY 1"
    );
    let rows: Vec<(String,)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).bind(user_id).bind(user_id).fetch_all(conn).await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// The actor of a staff route: `missing` when the caller acts for no
/// company, and a 403 ([`MENTOR_INACTIVE`]) for an inactive mentor.
///
/// # Errors
/// Those refusals, or a failed query.
pub async fn require(
    conn: &mut MySqlConnection,
    user_id: &str,
    wanted: Option<&str>,
    missing: ApiError,
) -> ApiResult<Actor> {
    match resolve(conn, user_id, wanted).await? {
        None => Err(missing),
        Some(a) if !a.acts() => Err(ApiError::coded(403, MENTOR_INACTIVE)),
        Some(a) => Ok(a),
    }
}

impl Actor {
    /// `Ok` for the owner or a co-admin; a 403 with `refusal` otherwise.
    ///
    /// # Errors
    /// The refusal.
    pub fn must_manage(&self, refusal: &str) -> ApiResult<()> {
        if self.manages() { Ok(()) } else { Err(ApiError::coded(403, refusal)) }
    }
}

/// The actor of an owner-or-co-admin route: `refusal` (body code 403) for
/// anyone else, an inactive mentor included (Django's
/// `is_company_owner_or_admin` text).
///
/// # Errors
/// The refusal, or a failed query.
pub async fn manager(
    conn: &mut MySqlConnection,
    user_id: &str,
    wanted: Option<&str>,
    refusal: &str,
) -> ApiResult<Actor> {
    match resolve(conn, user_id, wanted).await? {
        Some(a) if a.manages() => Ok(a),
        _ => Err(ApiError::coded(403, refusal)),
    }
}

/// [`resolve`] with the `company_id` of `raw_query`.
///
/// # Errors
/// A failed query.
pub async fn of_query(
    conn: &mut MySqlConnection,
    user_id: &str,
    raw_query: Option<&str>,
) -> sqlx::Result<Option<Actor>> {
    resolve(conn, user_id, wanted(raw_query).as_deref()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(standing: Standing) -> Actor {
        let company =
            Company { id: "c".into(), name: "C".into(), slug: "c".into(), owner_id: "o".into(), org_id: None };
        Actor { company, standing }
    }

    #[test]
    fn standings_grant_what_q1_says() {
        let table = [
            (Standing::Owner, (true, true, true, false)),
            (Standing::CoAdmin, (true, false, true, false)),
            (Standing::Mentor, (false, false, true, true)),
            (Standing::InactiveMentor, (false, false, false, false)),
        ];
        for (s, want) in table {
            let a = actor(s);
            assert_eq!((a.manages(), a.owns(), a.acts(), a.is_mentor()), want, "{s:?}");
        }
    }

    #[test]
    fn only_managers_pass_must_manage() {
        assert!(actor(Standing::CoAdmin).must_manage("x").is_ok());
        let refused = actor(Standing::Mentor).must_manage("no");
        assert!(matches!(refused, Err(ApiError::Coded { code: 403, .. })));
    }

    #[test]
    fn ranks_follow_the_sql() {
        let all: Vec<Standing> = (0..4).map(Standing::from_rank).collect();
        assert_eq!(all, [Standing::Owner, Standing::CoAdmin, Standing::Mentor, Standing::InactiveMentor]);
    }

    #[test]
    fn the_wanted_filter_comes_before_the_order() {
        let with = format!("{CANDIDATES}{WANTED}{BEST}");
        assert_eq!(with.matches('?').count(), 4);
        assert!(with.find("c.id = ?").unwrap() < with.find("ORDER BY").unwrap());
        assert!(BEST.contains("x.standing, x.at DESC"));
    }

    #[test]
    fn the_last_company_id_wins() {
        assert_eq!(wanted(Some("company_id=a&company_id=b")).as_deref(), Some("b"));
        assert_eq!(wanted(Some("other=1")), None);
    }
}
