//! Who may manage or review an event: the facts Django's event views read
//! (`can_manage_event` in `serializers.py`, `_get_user_company_org_ids`,
//! `_is_active_campus_member` and `_resolve_publish_authority` in
//! `manage_views.py`, `get_mentor_scopes` in
//! `api/dashboard/mentor/dash_mentor_helper.py`).
//!
//! - **A mentor's scopes** are the active grants of their approved mentor
//!   applications, and only while their mentor profile is active.
//! - **A campus member** holds a verified, non-alumni link to the campus.
//! - **A company's owners** are its registering user and its accepted
//!   co-admins, for a verified company (`is_company_owner_or_admin`).
//! - **A manager** (M) of an event created it, co-owns it, or acts for its
//!   organising company as owner, co-admin or company mentor.
//!
//! Every check reads on the caller's connection, so a write checks inside
//! its own transaction.

use platform::sql::Arg;
use sqlx::MySqlConnection;

use super::status::Standing;

/// The approved, active grants of a user, while their mentor profile is
/// active: `scope_type`, `scope_id`. One `?`: the user.
const GRANTS: &str = "SELECT g.scope_type, g.scope_id FROM mentor_scope_grant g
    JOIN mentor_application a ON a.id = g.application_id
    WHERE a.user_id = ? AND a.status = 'APPROVED' AND g.is_active = 1
      AND EXISTS (SELECT 1 FROM user_mentor um WHERE um.user_id = a.user_id AND um.is_active = 1)
    ORDER BY g.scope_type, g.scope_id";

/// A term on events `e`: the user (bound five times, [`manage_args`])
/// manages the event.
pub const MANAGES: &str = "(e.created_by = ?
    OR EXISTS (SELECT 1 FROM events_connection mc WHERE mc.event_id = e.id AND mc.entity_type = 'co_owner'
               AND mc.entity_id = ?)
    OR (e.organiser_type = 'company' AND e.organiser_org_id IS NOT NULL AND (
        EXISTS (SELECT 1 FROM company c WHERE c.org_id = e.organiser_org_id AND c.status = 'verified'
                AND (c.company_user_id = ? OR EXISTS (SELECT 1 FROM company_admin_link cl WHERE cl.company_id = c.id
                     AND cl.user_id = ? AND cl.status = 'Accepted')))
        OR EXISTS (SELECT 1 FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
                   JOIN user_mentor um ON um.user_id = a.user_id AND um.is_active = 1
                   WHERE a.user_id = ? AND a.status = 'APPROVED' AND g.is_active = 1
                     AND g.scope_type = 'COMPANY_MENTOR' AND g.scope_id = e.organiser_org_id))))";

/// The arguments of [`MANAGES`].
///
/// ```
/// assert_eq!(events::dash::access::manage_args("u").len(), 5);
/// ```
pub fn manage_args(user_id: &str) -> Vec<Arg> {
    vec![Arg::Str(user_id.to_owned()); 5]
}

/// A user's mentor grants (`get_mentor_scopes`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scopes(pub Vec<(String, Option<String>)>);

impl Scopes {
    /// The grants of `user_id` (none for an inactive mentor profile).
    ///
    /// # Errors
    /// A failed query.
    pub async fn of(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Self> {
        Ok(Self(sqlx::query_as(GRANTS).bind(user_id).fetch_all(conn).await?))
    }

    /// No grant at all.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Any grant of this type (`any(st == kind for st, _ in scopes)`).
    ///
    /// ```
    /// use events::dash::access::Scopes;
    /// let s = Scopes(vec![("IG_MENTOR".into(), None), ("CAMPUS_MENTOR".into(), Some("c1".into()))]);
    /// assert!(s.any("IG_MENTOR") && !s.any("COMPANY_MENTOR"));
    /// ```
    pub fn any(&self, kind: &str) -> bool {
        self.0.iter().any(|(k, _)| k == kind)
    }

    /// A grant of this type for this scope (`has_scope`).
    ///
    /// ```
    /// use events::dash::access::Scopes;
    /// let s = Scopes(vec![("CAMPUS_MENTOR".into(), Some("c1".into()))]);
    /// assert!(s.has("CAMPUS_MENTOR", Some("c1")) && !s.has("CAMPUS_MENTOR", Some("c2")) && !s.has("CAMPUS_MENTOR", None));
    /// ```
    pub fn has(&self, kind: &str, id: Option<&str>) -> bool {
        self.0.iter().any(|(k, i)| k == kind && i.as_deref() == id)
    }

    /// The scope ids of one type, in order (`get_scope_ids`).
    ///
    /// ```
    /// use events::dash::access::Scopes;
    /// let s = Scopes(vec![("CAMPUS_MENTOR".into(), Some("a".into())), ("CAMPUS_MENTOR".into(), None), ("IG_MENTOR".into(), Some("b".into()))]);
    /// assert_eq!(s.ids("CAMPUS_MENTOR"), ["a"]);
    /// ```
    pub fn ids(&self, kind: &str) -> Vec<&str> {
        self.0.iter().filter(|(k, _)| k == kind).filter_map(|(_, id)| id.as_deref()).collect()
    }
}

/// Whether the user is an active `MENTOR` of the IG (`user_ig_link`).
///
/// # Errors
/// A failed query.
pub async fn mentors_ig(conn: &mut MySqlConnection, user_id: &str, ig_id: Option<&str>) -> sqlx::Result<bool> {
    let Some(ig_id) = ig_id else { return Ok(false) };
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_ig_link WHERE user_id = ? AND ig_id = ? AND assignment_type = 'MENTOR'
                        AND is_active = 1)",
    )
    .bind(user_id)
    .bind(ig_id)
    .fetch_one(conn)
    .await
}

/// The IGs the user is an active `MENTOR` of, in id order.
///
/// # Errors
/// A failed query.
pub async fn mentored_igs(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT ig_id FROM user_ig_link WHERE user_id = ? AND assignment_type = 'MENTOR' AND is_active = 1
         ORDER BY ig_id",
    )
    .bind(user_id)
    .fetch_all(conn)
    .await
}

/// Whether the user owns, or is an accepted co-admin of, the verified
/// company of organisation `org_id`.
///
/// # Errors
/// A failed query.
pub async fn owns_company(conn: &mut MySqlConnection, user_id: &str, org_id: Option<&str>) -> sqlx::Result<bool> {
    let Some(org_id) = org_id else { return Ok(false) };
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM company c WHERE c.org_id = ? AND c.status = 'verified'
           AND (c.company_user_id = ? OR EXISTS (SELECT 1 FROM company_admin_link cl WHERE cl.company_id = c.id
                AND cl.user_id = ? AND cl.status = 'Accepted')))",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_one(conn)
    .await
}

/// The organisations of the verified companies the user owns or co-admins,
/// in id order.
///
/// # Errors
/// A failed query.
pub async fn owned_company_orgs(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT DISTINCT c.org_id FROM company c WHERE c.status = 'verified' AND c.org_id IS NOT NULL
           AND (c.company_user_id = ? OR EXISTS (SELECT 1 FROM company_admin_link cl WHERE cl.company_id = c.id
                AND cl.user_id = ? AND cl.status = 'Accepted'))
         ORDER BY c.org_id",
    )
    .bind(user_id)
    .bind(user_id)
    .fetch_all(conn)
    .await
}

/// Whether the user holds a verified, non-alumni link to the organisation.
///
/// # Errors
/// A failed query.
pub async fn campus_member(conn: &mut MySqlConnection, user_id: &str, org_id: Option<&str>) -> sqlx::Result<bool> {
    let Some(org_id) = org_id else { return Ok(false) };
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_organization_link WHERE user_id = ? AND org_id = ? AND verified = 1
                        AND (is_alumni = 0 OR is_alumni IS NULL))",
    )
    .bind(user_id)
    .bind(org_id)
    .fetch_one(conn)
    .await
}

/// Whether the user manages the event ([`MANAGES`]).
///
/// # Errors
/// A failed query.
pub async fn manages(conn: &mut MySqlConnection, user_id: &str, event_id: &str) -> sqlx::Result<bool> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM events e WHERE e.id = ? AND {MANAGES})");
    let args = manage_args(user_id);
    let q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(event_id);
    platform::bind_args!(q, &args).fetch_one(conn).await
}

/// The parts of an event the review routing reads.
#[derive(Debug, Clone, Copy)]
pub struct Organiser<'a> {
    /// `organiser_type`.
    pub kind: &'a str,
    /// `organiser_ig_id`.
    pub ig: Option<&'a str>,
    /// `organiser_org_id`.
    pub org: Option<&'a str>,
    /// `scope_org_id`.
    pub scope_org: Option<&'a str>,
}

/// The caller's [`Standing`] for one event (`_resolve_publish_authority`),
/// given whether they are an Admin and hold a campus authority title.
///
/// # Errors
/// A failed query.
pub async fn standing(
    conn: &mut MySqlConnection,
    user_id: &str,
    admin: bool,
    campus_title: bool,
    o: Organiser<'_>,
) -> sqlx::Result<Standing> {
    let mut s = Standing { admin, ..Standing::default() };
    match o.kind {
        "campus" => s.campus_authority = campus_title && campus_member(conn, user_id, o.org).await?,
        "campus_ig" => s.campus_mentor = Scopes::of(conn, user_id).await?.has("CAMPUS_MENTOR", o.scope_org),
        "global_ig" => {
            s.ig_mentor_assigned =
                Scopes::of(conn, user_id).await?.any("IG_MENTOR") && mentors_ig(conn, user_id, o.ig).await?;
        }
        "company" => s.company_owner = owns_company(conn, user_id, o.org).await?,
        _ => {}
    }
    Ok(s)
}
