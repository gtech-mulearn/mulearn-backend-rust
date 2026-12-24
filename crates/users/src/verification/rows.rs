//! A role request as `verification/` shows it: the link, its user and
//! place, every organisation and interest group of the user, and a profile
//! for Mentor, Company and Enabler requests. Each part is one query for the
//! whole page; Django spent two more queries per Mentor row (W2-USR-15).

use std::collections::HashMap;

use chrono::{NaiveDate, NaiveDateTime, Timelike};
use platform::sql::fetch_in;
use platform::time::{drf_datetime, py_str_datetime};
use serde_json::{Map, Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::search::by_user;

/// The columns of a [`Row`].
macro_rules! columns {
    () => {
        "SELECT l.id, u.id AS user_id, u.full_name, u.muid, u.discord_id, u.email, u.mobile, u.gender, u.dob,
                u.created_at AS joined, l.created_at, d.id AS district_id, d.name AS district_name,
                s.id AS state_id, s.name AS state_name, c.id AS country_id, c.name AS country_name, l.verified,
                r.id AS role_id, r.title AS role_title"
    };
}

/// A role link with its user and role: what the filter reads. `STRAIGHT_JOIN`
/// reads the links first: left to itself MySQL starts from every active user
/// (its `suspended_by` index) and probes each one's links, ten times slower.
macro_rules! linked {
    () => {
        "FROM user_role_link l STRAIGHT_JOIN `user` u ON u.id = l.user_id JOIN role r ON r.id = l.role_id"
    };
}

/// A role link with its user, role and place.
macro_rules! from {
    () => {
        concat!(
            linked!(),
            " LEFT JOIN district d ON d.id = u.district_id LEFT JOIN zone z ON z.id = d.zone_id
         LEFT JOIN state s ON s.id = z.state_id LEFT JOIN country c ON c.id = s.country_id"
        )
    };
}
pub(crate) use {columns, from, linked};

/// One role request.
#[derive(Debug, FromRow)]
pub struct Row {
    /// The link's id.
    pub id: String,
    /// Its user.
    pub user_id: String,
    full_name: String,
    muid: String,
    discord_id: Option<String>,
    email: String,
    mobile: Option<String>,
    gender: Option<String>,
    dob: Option<NaiveDate>,
    joined: NaiveDateTime,
    created_at: NaiveDateTime,
    district_id: Option<String>,
    district_name: Option<String>,
    state_id: Option<String>,
    state_name: Option<String>,
    country_id: Option<String>,
    country_name: Option<String>,
    /// Whether the link is verified.
    pub verified: bool,
    role_id: String,
    /// The role's title.
    pub role_title: String,
}

/// What a request's role profile is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A title containing "Mentor".
    Mentor,
    /// A title containing "Company".
    Company,
    /// A title containing "Enabler".
    Enabler,
    /// Any other title: no profile.
    Other,
}

/// Django's substring tests, in its order (case counts).
///
/// ```
/// use users::verification::rows::{Kind, kind};
/// assert_eq!(kind("Mentor"), Kind::Mentor);
/// assert_eq!(kind("Lead Enabler"), Kind::Enabler);
/// assert_eq!(kind("Company"), Kind::Company);
/// assert_eq!(kind("mentor"), Kind::Other);
/// ```
pub fn kind(title: &str) -> Kind {
    if title.contains("Mentor") {
        Kind::Mentor
    } else if title.contains("Company") {
        Kind::Company
    } else if title.contains("Enabler") {
        Kind::Enabler
    } else {
        Kind::Other
    }
}

/// Python's `repr()` of an aware UTC `datetime`, as `str()` of a dict holding
/// one writes it.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_micro_opt(10, 20, 0, 0).unwrap();
/// assert_eq!(users::verification::rows::py_datetime_repr(t), "datetime.datetime(2026, 1, 5, 10, 20, tzinfo=datetime.timezone.utc)");
/// let t = t.with_nanosecond(5_000).unwrap();
/// assert_eq!(users::verification::rows::py_datetime_repr(t), "datetime.datetime(2026, 1, 5, 10, 20, 0, 5, tzinfo=datetime.timezone.utc)");
/// # use chrono::Timelike;
/// ```
pub fn py_datetime_repr(t: NaiveDateTime) -> String {
    use chrono::Datelike;
    let mut parts = vec![t.year().to_string(), t.month().to_string(), t.day().to_string()];
    parts.push(t.hour().to_string());
    parts.push(t.minute().to_string());
    let (second, micro) = (t.second(), t.nanosecond() / 1000);
    if second != 0 || micro != 0 {
        parts.push(second.to_string());
    }
    if micro != 0 {
        parts.push(micro.to_string());
    }
    format!("datetime.datetime({}, tzinfo=datetime.timezone.utc)", parts.join(", "))
}

/// A Company profile's columns.
#[derive(Debug, FromRow)]
struct CompanyProfile {
    company_user_id: String,
    id: String,
    name: String,
    slug: Option<String>,
    description: Option<String>,
    industry_sector: Option<String>,
    company_size: Option<String>,
    website_link: Option<String>,
    linkedin_url: Option<String>,
    location: Option<String>,
    legal_name: Option<String>,
    registration_number: Option<String>,
    tax_id: Option<String>,
    status: Option<String>,
    verification_document_url: Option<String>,
    verification_requested_at: Option<NaiveDateTime>,
    rejection_reason: Option<String>,
    founded_year: Option<i16>,
}

/// The keys an export leaves out (W2-USR-27).
pub const NOT_EXPORTED: &[&str] = &["registration_number", "tax_id", "verification_document_url"];

impl CompanyProfile {
    /// `(key, JSON value, Python repr)` in Django's order.
    fn fields(&self) -> Vec<(&'static str, Value, String)> {
        let text = |k: &'static str, v: &Option<String>| (k, json!(v), platform::py::repr(&json!(v)));
        vec![
            ("type", json!("company"), "'company'".to_owned()),
            ("company_id", json!(self.id), platform::py::repr(&json!(self.id))),
            ("name", json!(self.name), platform::py::repr(&json!(self.name))),
            text("slug", &self.slug),
            text("description", &self.description),
            text("industry_sector", &self.industry_sector),
            text("company_size", &self.company_size),
            text("website_link", &self.website_link),
            text("linkedin_url", &self.linkedin_url),
            text("location", &self.location),
            text("legal_name", &self.legal_name),
            text("registration_number", &self.registration_number),
            text("tax_id", &self.tax_id),
            text("status", &self.status),
            text("verification_document_url", &self.verification_document_url),
            (
                "verification_requested_at",
                json!(self.verification_requested_at.map(drf_datetime)),
                self.verification_requested_at.map_or_else(|| "None".to_owned(), py_datetime_repr),
            ),
            text("rejection_reason", &self.rejection_reason),
            ("founded_year", json!(self.founded_year), platform::py::repr(&json!(self.founded_year))),
        ]
    }
}

/// A profile both ways: the JSON object and the text an export writes.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// As the list answers it.
    pub json: Value,
    /// As the export writes it (`str()` of the dict, some keys left out).
    pub text: String,
}

impl Profile {
    fn from_fields(fields: &[(&'static str, Value, String)]) -> Self {
        let json = Value::Object(fields.iter().map(|(k, v, _)| ((*k).to_owned(), v.clone())).collect::<Map<_, _>>());
        let kept: Vec<String> = fields
            .iter()
            .filter(|(k, _, _)| !NOT_EXPORTED.contains(k))
            .map(|(k, _, r)| format!("'{k}': {r}"))
            .collect();
        Self { json, text: format!("{{{}}}", kept.join(", ")) }
    }

    fn of(json: Value) -> Self {
        Self { text: platform::py::repr(&json), json }
    }
}

/// Everything a page of rows needs beyond the row itself.
#[derive(Debug, Default)]
pub struct Extras {
    orgs: HashMap<String, Vec<Value>>,
    igs: HashMap<String, Vec<Value>>,
    /// Mentor and company profiles apart: one user may have both requests
    /// pending, each row showing its own (W2-USR-37).
    mentors: HashMap<String, Profile>,
    companies: HashMap<String, Profile>,
}

/// An organisation link row: `(user_id, org id, title, type, department, year, verified)`.
type OrgRow = (String, String, String, String, Option<String>, Option<String>, bool);

/// A mentor profile row: `(user_id, about, expertise, hours, is_active)`.
type MentorRow = (String, Option<String>, Option<String>, Option<String>, bool);

impl Extras {
    /// Loads the organisations, interest groups and profiles of `rows`' users.
    ///
    /// # Errors
    /// A failed query.
    pub async fn load(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<Self> {
        let users: Vec<&str> = rows.iter().map(|r| r.user_id.as_str()).collect();
        let of = |k: Kind| -> Vec<&str> {
            rows.iter().filter(|r| kind(&r.role_title) == k).map(|r| r.user_id.as_str()).collect()
        };
        let (mentors, companies) = (of(Kind::Mentor), of(Kind::Company));
        let orgs: Vec<OrgRow> = fetch_in(
            pool,
            "SELECT l.user_id, o.id, o.title, o.org_type, d.title, l.graduation_year, l.verified
               FROM user_organization_link l JOIN organization o ON o.id = l.org_id
               LEFT JOIN department d ON d.id = l.department_id WHERE l.user_id IN ({ids}) ORDER BY l.id",
            &[],
            &users,
        )
        .await?;
        let igs: Vec<(String, String)> = fetch_in(
            pool,
            "SELECT l.user_id, g.name FROM user_ig_link l JOIN interest_group g ON g.id = l.ig_id
              WHERE l.user_id IN ({ids}) ORDER BY l.id",
            &[],
            &users,
        )
        .await?;
        let mentor_rows = mentor_profiles(pool, &mentors).await?;
        let found: Vec<CompanyProfile> = fetch_in(
            pool,
            "SELECT company_user_id, id, name, slug, description, industry_sector, company_size, website_link,
                    linkedin_url, location, legal_name, registration_number, tax_id, status,
                    verification_document_url, verification_requested_at, rejection_reason, founded_year
               FROM company WHERE company_user_id IN ({ids})",
            &[],
            &companies,
        )
        .await?;
        let companies = found.iter().map(|c| (c.company_user_id.clone(), Profile::from_fields(&c.fields()))).collect();
        let orgs = orgs.into_iter().map(|(u, id, title, kind, dept, year, verified)| {
            let org = json!({"org_id": id, "org_title": title, "org_type": kind, "department": dept,
                             "graduation_year": year, "verified": verified});
            (u, org)
        });
        Ok(Self {
            orgs: by_user(orgs.collect()),
            igs: by_user(igs.into_iter().map(|(u, name)| (u, json!(name))).collect()),
            mentors: mentor_rows,
            companies,
        })
    }

    /// `row`'s role profile (`None` for titles without one).
    pub fn profile(&self, row: &Row) -> Option<Profile> {
        match kind(&row.role_title) {
            Kind::Mentor => {
                Some(self.mentors.get(&row.user_id).cloned().unwrap_or_else(|| Profile::of(json!({"type": "mentor"}))))
            }
            Kind::Company => Some(
                self.companies.get(&row.user_id).cloned().unwrap_or_else(|| Profile::of(json!({"type": "company"}))),
            ),
            Kind::Enabler => Some(Profile::of(json!({
                "type": "enabler",
                "note": "Enabler-specific details are covered by the user fields above.",
            }))),
            Kind::Other => None,
        }
    }

    /// `row` as the list answers it.
    pub fn json(&self, row: &Row) -> Value {
        let place = |id: &Option<String>, name: &Option<String>| match (id, name) {
            (Some(id), Some(name)) => json!({"id": id, "name": name}),
            _ => Value::Null,
        };
        json!({
            "id": row.id,
            "user_id": row.user_id,
            "full_name": row.full_name,
            "muid": row.muid,
            "discord_id": row.discord_id,
            "email": row.email,
            "mobile": row.mobile,
            "gender": row.gender,
            "dob": row.dob.map(|d| d.to_string()),
            "joined": drf_datetime(row.joined),
            "created_at": drf_datetime(row.created_at),
            "district": place(&row.district_id, &row.district_name),
            "state": place(&row.state_id, &row.state_name),
            "country": place(&row.country_id, &row.country_name),
            "verified": row.verified,
            "role_id": row.role_id,
            "role_title": row.role_title,
            "organizations": self.orgs.get(&row.user_id).cloned().unwrap_or_default(),
            "interest_groups": self.igs.get(&row.user_id).cloned().unwrap_or_default(),
            "role_profile": self.profile(row).map(|p| p.json),
        })
    }

    /// `row` as the export writes it, in [`HEADER`](super::HEADER) order.
    pub fn cells(&self, row: &Row) -> Vec<String> {
        let mut out: Vec<String> = Vec::with_capacity(super::HEADER.len());
        let json = self.json(row);
        for key in super::HEADER {
            let cell = match *key {
                "joined" => py_str_datetime(row.joined),
                "role_profile" => self.profile(row).map(|p| p.text).unwrap_or_default(),
                key => platform::csv_export::cell(&json[key]),
            };
            out.push(cell);
        }
        out
    }
}

/// Mentor profiles of `users`: the `user_mentor` row, the active scopes of
/// approved applications, and the newest application's reason.
async fn mentor_profiles(pool: &MySqlPool, users: &[&str]) -> sqlx::Result<HashMap<String, Profile>> {
    let mentors: Vec<MentorRow> = fetch_in(
        pool,
        "SELECT user_id, about, expertise, hours, is_active FROM user_mentor WHERE user_id IN ({ids})",
        &[],
        users,
    )
    .await?;
    let scopes: Vec<(String, String)> = fetch_in(
        pool,
        "SELECT DISTINCT a.user_id, g.scope_type FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
          WHERE a.user_id IN ({ids}) AND a.status = 'APPROVED' AND g.is_active = 1 ORDER BY a.user_id, g.scope_type",
        &[],
        users,
    )
    .await?;
    let reasons: Vec<(String, Option<String>)> = fetch_in(
        pool,
        "SELECT user_id, reason FROM mentor_application WHERE user_id IN ({ids}) ORDER BY user_id, created_at DESC, id DESC",
        &[],
        users,
    )
    .await?;
    let mut tiers = by_user(scopes.into_iter().map(|(u, t)| (u, json!(t))).collect());
    let mut reason: HashMap<String, Option<String>> = HashMap::new();
    for (u, r) in reasons {
        reason.entry(u).or_insert(r);
    }
    let mut out = HashMap::new();
    for (user, about, expertise, hours, active) in mentors {
        let profile = json!({
            "type": "mentor",
            "tiers": tiers.remove(&user).unwrap_or_default(),
            "about": about,
            "expertise": expertise,
            "reason": reason.get(&user).cloned().flatten(),
            "hours_available": hours,
            "is_active": active,
        });
        out.insert(user, Profile::of(profile));
    }
    Ok(out)
}

/// The rows of one query, ready to show.
pub fn select(filter: &str) -> String {
    format!("{} {} WHERE {filter}", columns!(), from!())
}
