//! The interest-group card: Django's `InterestGroupSerializer`, for any
//! number of groups in a fixed number of queries.
//!
//! Django loads a page of groups with ~15 batched queries and counts members
//! with a subquery per row; here the rows come from one query ([`SELECT`],
//! the count included) and every related kind of row from one more query
//! for the whole page ([`cards`]). People and partners come in a fixed order
//! (W1-B40).

pub mod people;
pub mod projects;

use std::collections::HashMap;

use chrono::{NaiveDate, NaiveDateTime, Utc};
use platform::media::MediaStore;
use platform::sql::{Arg, fetch_in};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

/// Whether a caller sees the emails of a group's leads, mentors and think tank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Emails {
    /// As stored (the group's managers).
    Shown,
    /// Taken out (Django `_strip_emails`).
    Hidden,
}

/// An `interest_group` row with the names and counts the card shows.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct IgRow {
    /// Id.
    pub id: String,
    /// Name.
    pub name: String,
    resource: Option<String>,
    about: Option<String>,
    prerequisites: Option<String>,
    career_opportunities: Option<String>,
    top_blogs: Option<String>,
    people_to_follow: Option<String>,
    leads: Option<String>,
    thinktank: Option<String>,
    office_hours: Option<String>,
    /// Code.
    pub code: String,
    /// Category (a cluster name).
    pub category: String,
    /// Status.
    pub status: String,
    sponsor_status: Option<String>,
    sponsor_company_id: Option<String>,
    sponsor_name: Option<String>,
    sponsor_logo: Option<String>,
    updated_by: Option<String>,
    updated_at: NaiveDateTime,
    created_by: Option<String>,
    /// The creator's user id (the requester of a requested group).
    pub created_by_id: Option<String>,
    created_at: NaiveDateTime,
    /// Active learner links (`ACTIVE_LEARNER_FILTER`).
    pub members: i64,
}

/// `SELECT … FROM` of [`IgRow`] on `interest_group ig`, with the joins its
/// names need; callers add `WHERE` and `ORDER BY`.
pub const SELECT: &str = "SELECT ig.id, ig.name, ig.resource, ig.about, ig.prerequisites, ig.career_opportunities,
       ig.top_blogs, ig.people_to_follow, ig.leads, ig.thinktank, ig.office_hours, ig.code, ig.category, ig.status,
       ig.sponsor_status, ig.sponsor_company_id, c.name AS sponsor_name, c.logo AS sponsor_logo,
       uu.full_name AS updated_by, ig.updated_at, cu.full_name AS created_by, ig.created_by AS created_by_id,
       ig.created_at,
       (SELECT COUNT(*) FROM user_ig_link m
        WHERE m.ig_id = ig.id AND m.assignment_type = 'LEARNER' AND m.is_active = 1) AS members
FROM interest_group ig
LEFT JOIN company c ON c.id = ig.sponsor_company_id
LEFT JOIN `user` uu ON uu.id = ig.updated_by
LEFT JOIN `user` cu ON cu.id = ig.created_by";

/// A JSON text column as Django's `to_representation` shows it: parsed when
/// it is JSON, as stored otherwise.
///
/// ```
/// use groups::card::json_text;
/// use serde_json::json;
/// assert_eq!(json_text(Some("[1]")), json!([1]));
/// assert_eq!(json_text(Some("plain")), json!("plain"));
/// assert_eq!(json_text(Some("")), json!(""));
/// assert_eq!(json_text(None), json!(null));
/// ```
pub fn json_text(raw: Option<&str>) -> Value {
    match raw {
        None => Value::Null,
        Some(t) => serde_json::from_str(t).unwrap_or_else(|_| Value::from(t)),
    }
}

/// A media session row: group, link id, content id, type, title, date, link.
type MediaRow = (String, String, String, String, String, NaiveDate, Option<String>);

/// Upcoming and today's media sessions (not deleted) of each group, by date.
async fn media_links(pool: &MySqlPool, igs: &[&str], today: NaiveDate) -> sqlx::Result<HashMap<String, Vec<Value>>> {
    if igs.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<MediaRow> = fetch_in(
        pool,
        "SELECT l.ig_id, l.id, l.media_content_id, m.content_type, m.title, m.date, m.link
         FROM ig_media_content_link l JOIN media_content m ON m.id = l.media_content_id
         WHERE m.deleted_at IS NULL AND m.date >= ? AND l.ig_id IN ({ids}) ORDER BY m.date, l.id",
        &[Arg::Date(today)],
        igs,
    )
    .await?;
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for (ig, id, content, kind, title, date, link) in rows {
        let status = if date == today { "ongoing" } else { "upcoming" };
        out.entry(ig).or_default().push(json!({
            "id": id, "media_content_id": content, "content_type": kind, "title": title,
            "date": date.to_string(), "link": link, "status": status,
        }));
    }
    Ok(out)
}

/// Linked community partners of each group, in the order they were linked.
async fn partners(pool: &MySqlPool, igs: &[&str]) -> sqlx::Result<HashMap<String, Vec<Value>>> {
    let by_ig = catalog::partners::of_igs(pool, igs).await?;
    Ok(by_ig
        .into_iter()
        .map(|(ig, list)| (ig, list.iter().map(|p| json!(catalog::partners::Brief(p))).collect()))
        .collect())
}

/// What the cards of a page share: people, mentors, projects, images, media
/// sessions and partners, each loaded once.
struct Related {
    listed: people::Listed,
    mentors: HashMap<String, Vec<Value>>,
    projects: HashMap<String, Vec<Value>>,
    images: platform::ig_media::ImageMap,
    media_links: HashMap<String, Vec<Value>>,
    partners: HashMap<String, Vec<Value>>,
}

impl Related {
    async fn load(pool: &MySqlPool, media: &MediaStore, rows: &[IgRow]) -> sqlx::Result<Self> {
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        let muids: Vec<String> =
            rows.iter().flat_map(|r| [r.leads.as_deref(), r.thinktank.as_deref()]).flat_map(people::muids_in).collect();
        let (listed, mentors, projects, images, media_links, partners) = tokio::try_join!(
            people::by_muid(pool, media, &muids),
            people::mentors(pool, media, &ids),
            projects::by_ig(pool, media, &ids),
            platform::ig_media::load(pool, media, &ids),
            media_links(pool, &ids, Utc::now().date_naive()),
            partners(pool, &ids),
        )?;
        Ok(Self { listed, mentors, projects, images, media_links, partners })
    }

    /// One group's card, its people's emails as `emails` says.
    fn card(&mut self, ig: &IgRow, emails: Emails) -> Value {
        let images = self.images.get(&ig.id);
        let sponsored = ig.sponsor_status.as_deref() == Some("approved") && ig.sponsor_company_id.is_some();
        let people = |v: Value| if emails == Emails::Hidden { people::strip_emails(v) } else { v };
        let mentors = Value::Array(self.mentors.remove(&ig.id).unwrap_or_default());
        json!({
            "id": ig.id,
            "name": ig.name,
            "resource": ig.resource,
            "about": ig.about,
            "prerequisites": json_text(ig.prerequisites.as_deref()),
            "career_opportunities": json_text(ig.career_opportunities.as_deref()),
            "top_blogs": json_text(ig.top_blogs.as_deref()),
            "people_to_follow": json_text(ig.people_to_follow.as_deref()),
            "leads": people(people::people_field(ig.leads.as_deref(), &self.listed)),
            "mentors": people(mentors),
            "thinktank": people(people::people_field(ig.thinktank.as_deref(), &self.listed)),
            "office_hours": ig.office_hours,
            "icon_media_id": images.icon_media_id,
            "cover_media_id": images.cover_media_id,
            "icon_image": images.icon_image,
            "cover_image": images.cover_image,
            "code": ig.code,
            "category": ig.category,
            "status": ig.status,
            "members": ig.members,
            "media_content_links": self.media_links.remove(&ig.id).unwrap_or_default(),
            "is_sponsored": sponsored,
            "sponsor_company_name": if sponsored { ig.sponsor_name.as_deref() } else { None },
            "sponsor_company_logo": if sponsored { ig.sponsor_logo.as_deref() } else { None },
            "community_partners": self.partners.remove(&ig.id).unwrap_or_default(),
            "updated_by": ig.updated_by,
            "updated_at": drf_datetime(ig.updated_at),
            "created_by": ig.created_by,
            "created_at": drf_datetime(ig.created_at),
            "impact_projects": self.projects.remove(&ig.id).unwrap_or_default(),
        })
    }
}

/// The cards of `rows`, in their order; `emails` says, per group, whether
/// its people's emails are shown.
///
/// # Errors
/// A failed query.
pub async fn cards<F>(pool: &MySqlPool, media: &MediaStore, rows: &[IgRow], emails: F) -> sqlx::Result<Vec<Value>>
where
    F: Fn(&IgRow) -> Emails,
{
    let mut related = Related::load(pool, media, rows).await?;
    Ok(rows.iter().map(|ig| related.card(ig, emails(ig))).collect())
}

/// The group with this id that `filter` (on `ig`, no bound values) admits.
///
/// # Errors
/// A failed query.
pub async fn row(pool: &MySqlPool, id: &str, filter: &str) -> sqlx::Result<Option<IgRow>> {
    let sql = format!("{SELECT} WHERE ig.id = ? AND {filter} LIMIT 1");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(pool).await
}

/// Keys of a card, in Django's field order.
pub const FIELDS: [&str; 30] = [
    "id",
    "name",
    "resource",
    "about",
    "prerequisites",
    "career_opportunities",
    "top_blogs",
    "people_to_follow",
    "leads",
    "mentors",
    "thinktank",
    "office_hours",
    "icon_media_id",
    "cover_media_id",
    "icon_image",
    "cover_image",
    "code",
    "category",
    "status",
    "members",
    "media_content_links",
    "is_sponsored",
    "sponsor_company_name",
    "sponsor_company_logo",
    "community_partners",
    "updated_by",
    "updated_at",
    "created_by",
    "created_at",
    "impact_projects",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> IgRow {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(1, 2, 3).unwrap();
        IgRow {
            id: "g1".into(),
            name: "AI".into(),
            resource: None,
            about: Some("about".into()),
            prerequisites: Some(r#"["x"]"#.into()),
            career_opportunities: Some("plain".into()),
            top_blogs: None,
            people_to_follow: None,
            leads: Some(r#"[{"muid": "a@mulearn"}]"#.into()),
            thinktank: Some(r#"[{"name": "t", "email": "t@x"}]"#.into()),
            office_hours: None,
            code: "AI".into(),
            category: "coder".into(),
            status: "active".into(),
            sponsor_status: Some("approved".into()),
            sponsor_company_id: None,
            sponsor_name: Some("Co".into()),
            sponsor_logo: Some("logo".into()),
            updated_by: None,
            updated_at: t,
            created_by: Some("Ann".into()),
            created_by_id: Some("u1".into()),
            created_at: t,
            members: 4,
        }
    }

    fn related() -> Related {
        let mentor = json!({"muid": "m@mulearn", "full_name": "M", "email": "m@x", "profile_pic": null,
                            "company": null, "socials": {}});
        Related {
            listed: people::Listed::default(),
            mentors: HashMap::from([("g1".to_owned(), vec![mentor])]),
            projects: HashMap::new(),
            images: platform::ig_media::ImageMap::default(),
            media_links: HashMap::new(),
            partners: HashMap::new(),
        }
    }

    #[test]
    fn a_card_has_django_fields_in_order() {
        let card = related().card(&row(), Emails::Shown);
        let keys: Vec<&str> = card.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, FIELDS);
        assert_eq!(card["prerequisites"], json!(["x"]));
        assert_eq!(card["career_opportunities"], json!("plain"));
        assert_eq!(card["members"], json!(4));
        assert_eq!(card["created_at"], json!("2026-01-05T01:02:03Z"));
        assert_eq!(card["leads"][0]["email"], json!(null), "an unknown μID has null details");
        assert_eq!(card["mentors"][0]["email"], json!("m@x"));
        assert_eq!(card["thinktank"][0]["email"], json!("t@x"));
    }

    #[test]
    fn hidden_emails_leave_every_people_field() {
        let card = related().card(&row(), Emails::Hidden);
        for field in ["leads", "mentors", "thinktank"] {
            assert!(card[field][0].get("email").is_none(), "{field}: {card}");
        }
    }

    #[test]
    fn a_sponsor_shows_only_when_approved_with_a_company() {
        let mut ig = row();
        let card = related().card(&ig, Emails::Shown);
        assert_eq!((&card["is_sponsored"], &card["sponsor_company_name"]), (&json!(false), &json!(null)));
        ig.sponsor_company_id = Some("c1".into());
        let card = related().card(&ig, Emails::Shown);
        assert_eq!((&card["is_sponsored"], &card["sponsor_company_name"]), (&json!(true), &json!("Co")));
        assert_eq!(card["sponsor_company_logo"], json!("logo"));
        ig.sponsor_status = Some("pending".into());
        assert_eq!(related().card(&ig, Emails::Shown)["is_sponsored"], json!(false));
    }
}
