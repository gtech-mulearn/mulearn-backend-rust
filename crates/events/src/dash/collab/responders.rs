//! Who answers a collaborator invite (W4-EVT-14): one rule
//! gives both the people told of an invite and the people who may accept
//! or reject it ([`responders`]); `my-invites/` lists the same invites from
//! the caller's side ([`Answerer`]).
//!
//! | Invited | Answered by |
//! |---|---|
//! | an IG | holders of its `{code} IGLead` title |
//! | a campus | Campus Leads and Lead Enablers with a verified, non-alumni link to it |
//! | a company | the owner and accepted co-admins of the verified company |
//! | a campus IG | holders of `{code} CampusIGLead` with a verified, non-alumni link to the event's campus |
//!
//! Titles come from verified, active, unrevoked role links and are compared
//! casefolded (W4-EVT-11). An Admin answers only what this rule gives them.

use platform::permission::{RoleSet, role};
use platform::sql::fetch_in;
use sqlx::MySqlConnection;

use crate::dash::access;
use crate::dash::notice::company_people;
use crate::dash::organizer::{codes, holds};
use crate::rows::EventRow;

/// The titles that answer for a campus.
const CAMPUS_TITLES: [&str; 2] = [role::CAMPUS_LEAD, role::LEAD_ENABLER];

/// A verified, non-alumni organisation link of `uol`.
const LINKED: &str = "uol.verified = 1 AND (uol.is_alumni = 0 OR uol.is_alumni IS NULL)";

/// What an invite names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entity<'a> {
    /// `collab_ig`: an interest group.
    Ig(&'a str),
    /// `collab_campus`: a campus.
    Campus(&'a str),
    /// `collab_company`: a company's organisation.
    Company(&'a str),
    /// `collab_campus_ig`: a group's chapter at the event's campus.
    CampusIg {
        /// The group.
        ig: &'a str,
        /// The event's campus ([`event_campus`]).
        campus: Option<&'a str>,
    },
}

impl<'a> Entity<'a> {
    /// The entity of an invite of `kind` on an event at `campus`.
    ///
    /// ```
    /// use events::dash::collab::responders::Entity;
    /// assert_eq!(Entity::of("collab_ig", "g", None), Some(Entity::Ig("g")));
    /// assert_eq!(Entity::of("collab_campus_ig", "g", Some("c")), Some(Entity::CampusIg { ig: "g", campus: Some("c") }));
    /// assert_eq!(Entity::of("co_owner", "u", None), None);
    /// ```
    pub fn of(kind: &str, id: &'a str, campus: Option<&'a str>) -> Option<Self> {
        match kind {
            "collab_ig" => Some(Self::Ig(id)),
            "collab_campus" => Some(Self::Campus(id)),
            "collab_company" => Some(Self::Company(id)),
            "collab_campus_ig" => Some(Self::CampusIg { ig: id, campus }),
            _ => None,
        }
    }
}

/// The event's campus, on events `e`: the organiser for a campus event,
/// the scope campus for a campus IG event or a campus-scoped one.
pub const EVENT_CAMPUS: &str = "(CASE WHEN e.organiser_type = 'campus' THEN e.organiser_org_id
    WHEN e.organiser_type = 'campus_ig' OR e.scope IN ('campus', 'campus_ig') THEN e.scope_org_id END)";

/// [`EVENT_CAMPUS`] of a loaded event.
pub fn event_campus(e: &EventRow) -> Option<&str> {
    match (e.organiser_type.as_str(), e.scope.as_str()) {
        ("campus", _) => e.organiser_org_id.as_deref(),
        ("campus_ig", _) | (_, "campus" | "campus_ig") => e.scope_org_id.as_deref(),
        _ => None,
    }
}

/// The users holding one of `titles` (casefolded), with a verified,
/// non-alumni link to `org` when given, in id order.
async fn holders(conn: &mut MySqlConnection, titles: &[String], org: Option<&str>) -> sqlx::Result<Vec<String>> {
    let join = if org.is_some() {
        format!("JOIN user_organization_link uol ON uol.user_id = l.user_id AND uol.org_id = ? AND {LINKED}")
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT DISTINCT l.user_id, r.title FROM user_role_link l JOIN role r ON r.id = l.role_id {join}
         WHERE {} AND r.title IN ({{ids}}) ORDER BY l.user_id",
        platform::held_link!("l")
    );
    let before: Vec<platform::sql::Arg> = org.map(|o| platform::sql::Arg::Str(o.to_owned())).into_iter().collect();
    let rows: Vec<(String, String)> = fetch_in(conn, &sql, &before, titles).await?;
    let wanted: Vec<String> = titles.iter().map(|t| t.to_lowercase()).collect();
    let mut users: Vec<String> =
        rows.into_iter().filter(|(_, t)| wanted.contains(&t.to_lowercase())).map(|(u, _)| u).collect();
    users.dedup();
    Ok(users)
}

/// The code of group `ig`.
async fn code(conn: &mut MySqlConnection, ig: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT code FROM interest_group WHERE id = ?").bind(ig).fetch_optional(conn).await
}

/// Everyone who answers an invite to `entity`, and so is told of it, in id
/// order.
///
/// # Errors
/// A failed query.
pub async fn responders(conn: &mut MySqlConnection, entity: Entity<'_>) -> sqlx::Result<Vec<String>> {
    match entity {
        Entity::Ig(ig) => match code(conn, ig).await? {
            Some(code) => holders(conn, &[format!("{code}{}", role::PER_IG_LEAD_SUFFIX)], None).await,
            None => Ok(Vec::new()),
        },
        Entity::Campus(org) => holders(conn, &CAMPUS_TITLES.map(str::to_owned), Some(org)).await,
        Entity::Company(org) => {
            let mut people = company_people(conn, Some(org)).await?;
            people.sort();
            people.dedup();
            Ok(people)
        }
        Entity::CampusIg { ig, campus: Some(campus) } => match code(conn, ig).await? {
            Some(code) => holders(conn, &[format!("{code}{}", role::IG_CAMPUS_LEAD_SUFFIX)], Some(campus)).await,
            None => Ok(Vec::new()),
        },
        Entity::CampusIg { campus: None, .. } => Ok(Vec::new()),
    }
}

/// What one caller answers for: [`responders`] read from their side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answerer {
    igs: Vec<String>,
    campuses: Vec<String>,
    companies: Vec<String>,
    campus_igs: Vec<String>,
    linked: Vec<String>,
}

/// The ids of the groups whose code is one of `codes`, casefolded.
async fn ig_ids(conn: &mut MySqlConnection, codes: &[String]) -> sqlx::Result<Vec<String>> {
    let rows: Vec<(String, String)> =
        fetch_in(conn, "SELECT id, code FROM interest_group WHERE code IN ({ids}) ORDER BY id", &[], codes).await?;
    let wanted: Vec<String> = codes.iter().map(|c| c.to_lowercase()).collect();
    Ok(rows.into_iter().filter(|(_, c)| wanted.contains(&c.to_lowercase())).map(|(id, _)| id).collect())
}

impl Answerer {
    /// The answerer `user_id`, holding `roles`.
    ///
    /// # Errors
    /// A failed query.
    pub async fn of(conn: &mut MySqlConnection, user_id: &str, roles: &RoleSet) -> sqlx::Result<Self> {
        let igs = ig_ids(conn, &codes(roles, role::PER_IG_LEAD_SUFFIX)).await?;
        let campus_igs = ig_ids(conn, &codes(roles, role::IG_CAMPUS_LEAD_SUFFIX)).await?;
        let campus_title = CAMPUS_TITLES.iter().any(|t| holds(roles, t));
        let linked: Vec<String> = if campus_title || !campus_igs.is_empty() {
            let sql = format!(
                "SELECT DISTINCT uol.org_id FROM user_organization_link uol WHERE uol.user_id = ? AND {LINKED} ORDER BY uol.org_id"
            );
            sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(&mut *conn).await?
        } else {
            Vec::new()
        };
        let campuses = if campus_title { linked.clone() } else { Vec::new() };
        let companies = access::owned_company_orgs(conn, user_id).await?;
        Ok(Self { igs, campuses, companies, campus_igs, linked })
    }

    /// Whether they answer an invite to `entity`.
    pub fn answers(&self, entity: Entity<'_>) -> bool {
        let has = |list: &[String], id: &str| list.iter().any(|x| x == id);
        match entity {
            Entity::Ig(ig) => has(&self.igs, ig),
            Entity::Campus(org) => has(&self.campuses, org),
            Entity::Company(org) => has(&self.companies, org),
            Entity::CampusIg { ig, campus: Some(c) } => has(&self.campus_igs, ig) && has(&self.linked, c),
            Entity::CampusIg { campus: None, .. } => false,
        }
    }

    /// Every entity id they may answer for, whatever its type: the rows to
    /// read before [`answers`](Self::answers) decides.
    pub fn entity_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = [&self.igs, &self.campuses, &self.companies, &self.campus_igs]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}
