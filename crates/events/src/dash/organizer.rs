//! `GET dashboard/events/meta/organizer-options/` (`OrganizerOptionsAPI`,
//! `meta_views.py`), and the [`Authority`] it shows, which create also
//! checks.
//!
//! - **As μLearn**: Admins, Enablers and Lead Enablers.
//! - **As an IG**: the IGs of the caller's `{code} IGLead` titles, and for a
//!   mentor with an IG grant the IGs they actively mentor.
//! - **As a campus IG**: the IGs of `{code} CampusIGLead` titles, and for a
//!   campus mentor the IGs with an active chapter at their campuses.
//! - **As a campus**: for a Campus, Zonal or District Campus Lead, the
//!   College and School links that are verified and not alumni.
//! - **As a company**: the verified companies the caller owns or co-admins,
//!   and for a mentor their company grants.
//!
//! Titles are compared casefolded (W4-EVT-11). Lists are by name
//! (W4-EVT-12). `campus_context` is the caller's campus: their first
//! campus-mentor grant, otherwise their newest verified College link
//! (W4-EVT-11; Django took any College link).

use axum::extract::State;
use axum::response::Response;
use platform::Core;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult, Message};
use platform::permission::Permission;
use platform::permission::{RoleSet, role};
use platform::sql::fetch_in;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::access::{self, Scopes};
use super::meta::ig_options;
use crate::EventsState;

/// The data role of mentors.
pub const MENTOR: &str = "Mentor";

/// Whether the caller holds the title, casefolded.
///
/// ```
/// use events::dash::organizer::holds;
/// let roles = platform::permission::RoleSet::from_titles(["campus lead"]);
/// assert!(holds(&roles, "Campus Lead") && !holds(&roles, "Admins"));
/// ```
pub fn holds(roles: &RoleSet, title: &str) -> bool {
    roles.titles().any(|t| t.to_lowercase() == title.to_lowercase())
}

/// The codes of the titles ending in `suffix`, casefolded.
///
/// ```
/// use events::dash::organizer::codes;
/// let roles = platform::permission::RoleSet::from_titles(["AI IGLead", "web iglead", "AI CampusIGLead", "IG Lead"]);
/// assert_eq!(codes(&roles, " IGLead"), ["AI", "web"]);
/// assert_eq!(codes(&roles, " CampusIGLead"), ["AI"]);
/// ```
pub fn codes(roles: &RoleSet, suffix: &str) -> Vec<String> {
    roles
        .titles()
        .filter_map(|t| {
            let cut = t.len().checked_sub(suffix.len())?;
            (t.is_char_boundary(cut) && t[cut..].eq_ignore_ascii_case(suffix)).then(|| t[..cut].to_owned())
        })
        .collect()
}

/// An `(id, name, code)` IG row.
pub type IgRow = (String, String, String);

/// What the caller may create events as.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Authority {
    /// As μLearn (`admin`; `event.organise_as_mulearn`).
    pub admin: bool,
    /// As these IGs (`global_ig`).
    pub igs: Vec<IgRow>,
    /// As chapters of these IGs (`campus_ig`).
    pub campus_igs: Vec<IgRow>,
    /// As these campuses: id, title, org type.
    pub campuses: Vec<(String, String, String)>,
    /// As these companies: organisation id and title.
    pub companies: Vec<(String, String)>,
}

/// Appends the rows whose id is not yet listed.
fn merge<T: Clone>(into: &mut Vec<T>, rows: Vec<T>, id: impl Fn(&T) -> &str) {
    for row in rows {
        if !into.iter().any(|r| id(r) == id(&row)) {
            into.push(row);
        }
    }
}

/// IG rows by code or id (`column`), by name.
async fn igs_by(conn: &mut MySqlConnection, column: &str, keys: &[impl AsRef<str>]) -> sqlx::Result<Vec<IgRow>> {
    let sql = format!("SELECT id, name, code FROM interest_group WHERE {column} IN ({{ids}}) ORDER BY name, id");
    fetch_in(conn, &sql, &[], keys).await
}

impl Authority {
    /// The authority of `user_id` holding `roles`; `as_mulearn` holds
    /// `event.organise_as_mulearn`.
    ///
    /// # Errors
    /// A failed query.
    pub async fn of(
        conn: &mut MySqlConnection,
        user_id: &str,
        (roles, as_mulearn): (&RoleSet, bool),
    ) -> sqlx::Result<Self> {
        let mut a = Self { admin: as_mulearn, ..Self::default() };
        a.igs = igs_by(conn, "code", &codes(roles, role::PER_IG_LEAD_SUFFIX)).await?;
        a.campus_igs = igs_by(conn, "code", &codes(roles, role::IG_CAMPUS_LEAD_SUFFIX)).await?;
        if [role::CAMPUS_LEAD, role::ZONAL_CAMPUS_LEAD, role::DISTRICT_CAMPUS_LEAD].iter().any(|t| holds(roles, t)) {
            a.campuses = sqlx::query_as(
                "SELECT o.id, o.title, o.org_type FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                  WHERE l.user_id = ? AND l.verified = 1 AND (l.is_alumni = 0 OR l.is_alumni IS NULL)
                    AND o.org_type IN ('College', 'School')
                  ORDER BY o.title, o.id",
            )
            .bind(user_id)
            .fetch_all(&mut *conn)
            .await?;
        }
        let owned = access::owned_company_orgs(conn, user_id).await?;
        a.companies = fetch_in(
            &mut *conn,
            "SELECT id, title FROM organization WHERE id IN ({ids}) ORDER BY title, id",
            &[],
            &owned,
        )
        .await?;
        if holds(roles, MENTOR) {
            let scopes = Scopes::of(conn, user_id).await?;
            let mentored: Vec<(String, String)> = fetch_in(
                &mut *conn,
                "SELECT id, title FROM organization WHERE id IN ({ids}) ORDER BY title, id",
                &[],
                &scopes.ids("COMPANY_MENTOR"),
            )
            .await?;
            merge(&mut a.companies, mentored, |r| &r.0);
            if scopes.any("IG_MENTOR") {
                let ids = access::mentored_igs(conn, user_id).await?;
                let rows = igs_by(conn, "id", &ids).await?;
                merge(&mut a.igs, rows, |r| &r.0);
            }
            let campuses = scopes.ids("CAMPUS_MENTOR");
            let rows: Vec<IgRow> = fetch_in(
                &mut *conn,
                "SELECT DISTINCT ig.id, ig.name, ig.code FROM interest_group ig
                   JOIN campus_ig_chapter c ON c.ig_id = ig.id AND c.is_active = 1
                  WHERE c.org_id IN ({ids}) ORDER BY ig.name, ig.id",
                &[],
                &campuses,
            )
            .await?;
            merge(&mut a.campus_igs, rows, |r| &r.0);
        }
        Ok(a)
    }

    /// The 403 text for an organiser the caller does not hold.
    ///
    /// ```
    /// use events::dash::organizer::Authority;
    /// assert_eq!(Authority::refusal("admin"), "You are not authorized to create events as muLearn.");
    /// assert_eq!(Authority::refusal("campus_ig"), "You are not authorized to create events for this Campus IG.");
    /// ```
    pub fn refusal(kind: &str) -> String {
        let what = match kind {
            "admin" => "as muLearn",
            "global_ig" => "for this Interest Group",
            "campus_ig" => "for this Campus IG",
            "campus" => "for this campus",
            "company" => "for this company",
            _ => "as this organiser",
        };
        format!("You are not authorized to create events {what}.")
    }

    /// Whether the caller may organise as `kind` with this IG or
    /// organisation.
    ///
    /// ```
    /// use events::dash::organizer::Authority;
    /// let a = Authority { igs: vec![("ig1".into(), "AI".into(), "AI".into())], ..Authority::default() };
    /// assert!(a.allows("global_ig", Some("ig1"), None) && !a.allows("global_ig", Some("ig2"), None));
    /// assert!(!a.allows("admin", None, None) && !a.allows("partner", None, None));
    /// ```
    pub fn allows(&self, kind: &str, ig: Option<&str>, org: Option<&str>) -> bool {
        let ig_in = |list: &[IgRow]| ig.is_some_and(|ig| list.iter().any(|r| r.0 == ig));
        match kind {
            "admin" => self.admin,
            "global_ig" => ig_in(&self.igs),
            "campus_ig" => ig_in(&self.campus_igs),
            "campus" => org.is_some_and(|o| self.campuses.iter().any(|r| r.0 == o)),
            "company" => org.is_some_and(|o| self.companies.iter().any(|r| r.0 == o)),
            _ => false,
        }
    }
}

/// The caller's campus (`_resolve_creator_campus_id`): their first
/// campus-mentor grant, otherwise their newest verified College link.
///
/// # Errors
/// A failed query.
pub async fn creator_campus(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<String>> {
    let scopes = Scopes::of(conn, user_id).await?;
    match scopes.ids("CAMPUS_MENTOR").first() {
        Some(id) => Ok(Some((*id).to_owned())),
        None => users::org_verify::campus_college(conn, user_id).await,
    }
}

/// The options body of an [`Authority`].
async fn body(core: &Core, a: &Authority, context: Option<(String, String)>) -> sqlx::Result<Value> {
    let campus: Vec<Value> = a
        .campuses
        .iter()
        .map(|(id, title, org_type)| json!({ "id": id, "title": title, "org_type": org_type }))
        .collect();
    let company: Vec<Value> = a.companies.iter().map(|(id, title)| json!({ "id": id, "title": title })).collect();
    Ok(json!({
        "can_create_as_ig": ig_options(core, &a.igs).await?,
        "can_create_as_campus_ig": ig_options(core, &a.campus_igs).await?,
        "can_create_as_campus": campus,
        "can_create_as_company": company,
        "can_create_as_admin": a.admin,
        "campus_context": context.map(|(id, title)| json!({ "id": id, "title": title })),
    }))
}

/// `GET dashboard/events/meta/organizer-options/`.
pub async fn options(State(st): State<EventsState>, user: AuthUser) -> ApiResult<Response> {
    let core = &st.core;
    let roles = core.permissions.roles(user.id()).await?;
    let mut conn = core.pool.acquire().await?;
    let as_mulearn = core.permissions.everywhere(&user, Permission::EventOrganiseAsMulearn).await?;
    let authority = Authority::of(&mut conn, user.id(), (&roles, as_mulearn)).await?;
    let context: Option<(String, String)> = match creator_campus(&mut conn, user.id()).await? {
        Some(id) => {
            sqlx::query_as("SELECT id, title FROM organization WHERE id = ?")
                .bind(&id)
                .fetch_optional(&mut *conn)
                .await?
        }
        None => None,
    };
    drop(conn);
    let data = body(core, &authority, context).await?;
    Ok(envelope::ok_with(&Message::general("Organiser options retrieved."), &data))
}
