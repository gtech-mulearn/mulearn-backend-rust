//! People on interest-group pages: leads and think tank (JSON text in the IG
//! row, `[{"muid": ...}, ...]`) and active mentors (from `user_ig_link`).
//! Django: `_resolve_muid_list`, `_resolve_ig_mentors` and `_strip_emails` in
//! `api/dashboard/ig/dash_ig_serializer.py`.
//!
//! Entries are built with the user's email, as Django builds them;
//! [`strip_emails`] then takes it out for every caller who may not see it.
//! A listed μID names a user only when it is exactly the stored μID (Django
//! looks it up in a dict); the collation would also match other cases and
//! accents.

use std::collections::{HashMap, HashSet};

use platform::media::{MediaStore, Picture};
use platform::sql::{IDS, fetch_in, query_in};
use serde_json::{Map, Value, json};
use sqlx::{MySqlPool, Row};

/// The social profile fields, in Django's order.
pub const SOCIALS: [&str; 9] =
    ["github", "facebook", "instagram", "linkedin", "dribble", "behance", "stackoverflow", "medium", "hackerrank"];

/// A user as the IG pages show them.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    /// User id.
    pub id: String,
    /// Stored μID.
    pub muid: String,
    /// Full name.
    pub full_name: String,
    /// Email.
    pub email: String,
    /// Profile picture URL, if the file exists.
    pub profile_pic: Option<String>,
    /// The nine social fields (all `null` without a socials row).
    pub socials: Value,
}

/// The users a leads or think-tank column names, by exact stored μID.
#[derive(Debug, Clone, Default)]
pub struct Listed(HashMap<String, Person>);

impl Listed {
    /// The user with exactly this μID.
    pub fn get(&self, muid: &str) -> Option<&Person> {
        self.0.get(muid)
    }
}

impl FromIterator<Person> for Listed {
    fn from_iter<I: IntoIterator<Item = Person>>(people: I) -> Self {
        Self(people.into_iter().map(|p| (p.muid.clone(), p)).collect())
    }
}

/// The string μIDs a leads or think-tank column names (others match no user).
///
/// ```
/// use groups::card::people::muids_in;
/// assert_eq!(muids_in(Some(r#"[{"muid": "a@mulearn"}, {"muid": 5}, "b"]"#)), vec!["a@mulearn"]);
/// assert!(muids_in(Some("not json")).is_empty());
/// ```
pub fn muids_in(raw: Option<&str>) -> Vec<String> {
    let Some(Value::Array(items)) = raw.and_then(|t| serde_json::from_str(t).ok()) else { return Vec::new() };
    items
        .iter()
        .filter_map(|i| i.get("muid").and_then(Value::as_str))
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Drops `email` from every object of a list (Django `_strip_emails`);
/// anything else is left as it is.
///
/// ```
/// use groups::card::people::strip_emails;
/// use serde_json::json;
/// assert_eq!(strip_emails(json!([{"muid": "a", "email": "e"}, 7])), json!([{"muid": "a"}, 7]));
/// assert_eq!(strip_emails(json!({"email": "e"})), json!({"email": "e"}));
/// ```
pub fn strip_emails(mut value: Value) -> Value {
    if let Value::Array(items) = &mut value {
        for item in items.iter_mut().filter_map(Value::as_object_mut) {
            item.shift_remove("email");
        }
    }
    value
}

/// One listed person: name, email, picture and socials, or `null` details
/// for a μID that names no user.
fn entry(muid: &Value, people: &Listed) -> Value {
    match muid.as_str().and_then(|m| people.get(m)) {
        Some(p) => json!({
            "muid": muid, "full_name": p.full_name, "email": p.email, "profile_pic": p.profile_pic,
            "socials": p.socials,
        }),
        None => json!({ "muid": muid, "full_name": null, "email": null, "profile_pic": null }),
    }
}

/// A parsed leads or think-tank value, enriched; `None` where Django's
/// lookup raises (a list or object μID) and the raw text is kept.
fn enrich(value: Value, people: &Listed) -> Option<Value> {
    let Value::Array(items) = value else { return Some(value) };
    let muid_of = |i: &Value| i.as_object().map(|o| o.get("muid").cloned().unwrap_or(Value::Null));
    if !items.iter().filter_map(muid_of).any(|m| platform::py::truthy(&m)) {
        return Some(Value::Array(items));
    }
    if items.iter().filter_map(muid_of).any(|m| m.is_array() || m.is_object()) {
        return None;
    }
    Some(Value::Array(items.into_iter().map(|i| muid_of(&i).map_or(i, |m| entry(&m, people))).collect()))
}

/// A leads or think-tank column, enriched as Django's serializer does it
/// (emails included: see [`strip_emails`]).
///
/// ```
/// use serde_json::json;
/// use groups::card::people::{Listed, people_field};
/// let none = Listed::default();
/// assert_eq!(people_field(None, &none), json!(null));
/// assert_eq!(people_field(Some("oops"), &none), json!("oops"));
/// assert_eq!(people_field(Some(r#"{"a": 1}"#), &none), json!({"a": 1}));
/// assert_eq!(people_field(Some(r#"[{"name": "x", "email": "e"}]"#), &none), json!([{"name": "x", "email": "e"}]));
/// assert_eq!(
///     people_field(Some(r#"[{"muid": "gone@mulearn"}, 7, {"name": "x"}]"#), &none),
///     json!([{"muid": "gone@mulearn", "full_name": null, "email": null, "profile_pic": null}, 7,
///            {"muid": null, "full_name": null, "email": null, "profile_pic": null}])
/// );
/// let raw = r#"[{"muid": "a@mulearn"}, {"muid": ["b"]}]"#;
/// assert_eq!(people_field(Some(raw), &none), json!(raw));
/// ```
pub fn people_field(raw: Option<&str>, people: &Listed) -> Value {
    match raw {
        None => Value::Null,
        Some("") => Value::from(""),
        Some(t) => match serde_json::from_str(t) {
            Ok(v) => enrich(v, people).unwrap_or_else(|| Value::from(t)),
            Err(_) => Value::from(t),
        },
    }
}

/// Socials per user; the newest row wins where a user has several.
async fn socials(pool: &MySqlPool, ids: &[String]) -> sqlx::Result<HashMap<String, Value>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql =
        format!("SELECT user_id, {} FROM socials WHERE user_id IN ({IDS}) ORDER BY created_at, id", SOCIALS.join(", "));
    let mut out = HashMap::new();
    for row in query_in(&sql, &[], ids).fetch_all(pool).await? {
        let mut m = Map::new();
        for c in SOCIALS {
            m.insert(c.to_owned(), Value::from(row.try_get::<Option<String>, _>(c)?));
        }
        out.insert(row.try_get("user_id")?, Value::Object(m));
    }
    Ok(out)
}

/// A user row: id, μID, name and email.
type UserRow = (String, String, String, String);

/// Users, completed with pictures and socials.
async fn complete(pool: &MySqlPool, media: &MediaStore, users: Vec<UserRow>) -> sqlx::Result<Vec<Person>> {
    let ids: Vec<String> = users.iter().map(|u| u.0.clone()).collect();
    let (pics, socials) = tokio::join!(media.urls(Picture::Profile, ids.clone()), socials(pool, &ids));
    let socials = socials?;
    let empty = Value::Object(SOCIALS.iter().map(|c| ((*c).to_owned(), Value::Null)).collect());
    Ok(users
        .into_iter()
        .zip(pics)
        .map(|((id, muid, full_name, email), profile_pic)| {
            let socials = socials.get(&id).cloned().unwrap_or_else(|| empty.clone());
            Person { id, muid, full_name, email, profile_pic, socials }
        })
        .collect())
}

/// The listed users' query: active accounts only.
const LISTED: &str = concat!(
    "SELECT u.id, u.muid, u.full_name, u.email FROM `user` u WHERE u.muid IN ({ids}) AND ",
    platform::active_user!()
);

/// The active users these μIDs name, keyed by their exact stored μID. A
/// suspended or erased account names no one, as Django's `User.objects`.
///
/// # Errors
/// A failed query.
pub async fn by_muid(pool: &MySqlPool, media: &MediaStore, muids: &[String]) -> sqlx::Result<Listed> {
    let wanted: HashSet<&str> = muids.iter().map(String::as_str).collect();
    if wanted.is_empty() {
        return Ok(Listed::default());
    }
    let list: Vec<&str> = wanted.iter().copied().collect();
    let found: Vec<UserRow> = fetch_in(pool, LISTED, &[], &list).await?;
    let users: Vec<_> = found.into_iter().filter(|u| wanted.contains(u.1.as_str())).collect();
    Ok(complete(pool, media, users).await?.into_iter().collect())
}

/// Active mentors of each IG, in the order they were linked, as
/// `{muid, full_name, email, profile_pic, company, socials}`.
///
/// # Errors
/// A failed query.
pub async fn mentors(pool: &MySqlPool, media: &MediaStore, igs: &[&str]) -> sqlx::Result<HashMap<String, Vec<Value>>> {
    if igs.is_empty() {
        return Ok(HashMap::new());
    }
    let links: Vec<(String, String, String, String, String)> = fetch_in(
        pool,
        "SELECT l.ig_id, u.id, u.muid, u.full_name, u.email FROM user_ig_link l JOIN `user` u ON u.id = l.user_id
         WHERE l.ig_id IN ({ids}) AND l.assignment_type = 'MENTOR' AND l.is_active = 1 ORDER BY l.created_at, l.id",
        &[],
        igs,
    )
    .await?;
    let mut seen = HashSet::new();
    let users: Vec<UserRow> = links
        .iter()
        .filter(|l| seen.insert(l.1.clone()))
        .map(|l| (l.1.clone(), l.2.clone(), l.3.clone(), l.4.clone()))
        .collect();
    let ids: Vec<String> = users.iter().map(|u| u.0.clone()).collect();
    let (people, companies) = tokio::try_join!(complete(pool, media, users), companies(pool, &ids))?;
    let people: HashMap<&str, &Person> = people.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for (ig, user, ..) in &links {
        let Some(p) = people.get(user.as_str()) else { continue };
        out.entry(ig.clone()).or_default().push(json!({
            "muid": p.muid, "full_name": p.full_name, "email": p.email, "profile_pic": p.profile_pic,
            "company": companies.get(user).cloned().flatten(), "socials": p.socials,
        }));
    }
    Ok(out)
}

/// A mentor's company (Django `_mentor_company`): the organisation of their
/// approved application (the newest, where there are several), else their
/// first company link; `null` without an approved application.
async fn companies(pool: &MySqlPool, ids: &[String]) -> sqlx::Result<HashMap<String, Option<String>>> {
    let apps: Vec<(String, Option<String>, Option<String>)> = fetch_in(
        pool,
        "SELECT a.user_id, a.org_id, o.title FROM mentor_application a LEFT JOIN organization o ON o.id = a.org_id
         WHERE a.user_id IN ({ids}) AND a.status = 'APPROVED' ORDER BY a.created_at, a.id",
        &[],
        ids,
    )
    .await?;
    let apps: HashMap<String, (Option<String>, Option<String>)> =
        apps.into_iter().map(|(u, org, title)| (u, (org, title))).collect();
    let links: Vec<(String, String)> = fetch_in(
        pool,
        "SELECT l.user_id, o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id IN ({ids}) AND o.org_type = 'Company' ORDER BY l.id",
        &[],
        ids,
    )
    .await?;
    let mut first_company: HashMap<String, String> = HashMap::new();
    for (u, title) in links {
        first_company.entry(u).or_insert(title);
    }
    Ok(apps
        .into_iter()
        .map(|(u, (org, title))| {
            let company = if org.is_some() { title } else { first_company.get(&u).cloned() };
            (u, company)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn person(muid: &str) -> Person {
        Person {
            id: "u1".into(),
            muid: muid.into(),
            full_name: "Ann".into(),
            email: "ann@x.org".into(),
            profile_pic: None,
            socials: json!({}),
        }
    }

    #[test]
    fn found_people_get_their_details_and_stored_email() {
        let people: Listed = [person("a@mulearn")].into_iter().collect();
        let out = people_field(Some(r#"[{"muid": "a@mulearn", "email": "x"}]"#), &people);
        let ann =
            json!({"muid": "a@mulearn", "full_name": "Ann", "email": "ann@x.org", "profile_pic": null, "socials": {}});
        assert_eq!(out, json!([ann]));
        assert_eq!(
            strip_emails(out),
            json!([{"muid": "a@mulearn", "full_name": "Ann", "profile_pic": null, "socials": {}}])
        );
    }

    #[test]
    fn other_case_muid_is_not_the_user() {
        let people: Listed = [person("a@mulearn")].into_iter().collect();
        let out = people_field(Some(r#"[{"muid": "A@mulearn"}]"#), &people);
        assert_eq!(out, json!([{"muid": "A@mulearn", "full_name": null, "email": null, "profile_pic": null}]));
    }

    proptest! {
        /// Once stripped, no list column carries an `email` key.
        #[test]
        fn stripped_never_shows_emails(names in proptest::collection::vec("[a-z]{0,4}", 0..5), with_muid in any::<bool>()) {
            let items: Vec<Value> = names.iter().map(|n| {
                if with_muid { json!({"muid": n, "email": "e"}) } else { json!({"name": n, "email": "e"}) }
            }).collect();
            let raw = Value::Array(items).to_string();
            let out = strip_emails(people_field(Some(&raw), &[person("a")].into_iter().collect()));
            prop_assert!(!out.to_string().contains("\"email\""));
        }
    }
}
