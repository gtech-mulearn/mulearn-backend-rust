//! `GET public/ig/{pk}/` (`common_views.py::IGDetailAPI`): one active
//! interest group as `InterestGroupSerializer` shows it with emails stripped,
//! under `interestGroup`; 400 "Interest Group Not Found" otherwise.
//!
//! Django reads each group's mentors, socials and companies with a query per
//! mentor (W1-B15); here each kind of row is one query. Mentors, media
//! sessions and partners come in a fixed order (W1-B40).

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime, Utc};
use platform::envelope::{self, ApiError, ApiResult};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{people, projects};
use crate::SiteState;

#[derive(sqlx::FromRow)]
struct IgRow {
    id: String,
    name: String,
    resource: Option<String>,
    about: Option<String>,
    prerequisites: Option<String>,
    career_opportunities: Option<String>,
    top_blogs: Option<String>,
    people_to_follow: Option<String>,
    leads: Option<String>,
    thinktank: Option<String>,
    office_hours: Option<String>,
    code: String,
    category: String,
    status: String,
    sponsor_status: Option<String>,
    sponsor_company_id: Option<String>,
    sponsor_name: Option<String>,
    sponsor_logo: Option<String>,
    updated_by: Option<String>,
    updated_at: NaiveDateTime,
    created_by: Option<String>,
    created_at: NaiveDateTime,
}

#[derive(sqlx::FromRow)]
struct MediaRow {
    id: String,
    media_content_id: String,
    content_type: String,
    title: String,
    date: NaiveDate,
    link: Option<String>,
}

#[derive(sqlx::FromRow)]
struct PartnerRow {
    id: String,
    name: String,
    logo_key: Option<String>,
    description: Option<String>,
    linkedin: Option<String>,
    github: Option<String>,
    website: Option<String>,
    instagram: Option<String>,
}

const IG: &str =
    "SELECT ig.id, ig.name, ig.resource, ig.about, ig.prerequisites, ig.career_opportunities, ig.top_blogs,
       ig.people_to_follow, ig.leads, ig.thinktank, ig.office_hours, ig.code, ig.category, ig.status,
       ig.sponsor_status, ig.sponsor_company_id, c.name AS sponsor_name, c.logo AS sponsor_logo,
       uu.full_name AS updated_by, ig.updated_at, cu.full_name AS created_by, ig.created_at
FROM interest_group ig
LEFT JOIN company c ON c.id = ig.sponsor_company_id
LEFT JOIN `user` uu ON uu.id = ig.updated_by
LEFT JOIN `user` cu ON cu.id = ig.created_by
WHERE ig.id = ? AND ig.status = 'active' LIMIT 1";

/// Upcoming and today's media sessions (not deleted), by date.
async fn media_links(pool: &MySqlPool, ig: &str, today: NaiveDate) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<MediaRow> = sqlx::query_as(
        "SELECT l.id, l.media_content_id, m.content_type, m.title, m.date, m.link
         FROM ig_media_content_link l JOIN media_content m ON m.id = l.media_content_id
         WHERE l.ig_id = ? AND m.deleted_at IS NULL AND m.date >= ? ORDER BY m.date, l.id",
    )
    .bind(ig)
    .bind(today)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|m| {
            let status = if m.date == today { "ongoing" } else { "upcoming" };
            json!({
                "id": m.id, "media_content_id": m.media_content_id, "content_type": m.content_type,
                "title": m.title, "date": m.date.to_string(), "link": m.link, "status": status,
            })
        })
        .collect())
}

/// Linked community partners, in the order they were linked.
async fn partners(pool: &MySqlPool, ig: &str) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<PartnerRow> = sqlx::query_as(
        "SELECT p.id, p.name, p.logo_key, p.description, p.linkedin, p.github, p.website, p.instagram
         FROM ig_community_partner_link l JOIN community_partner p ON p.id = l.community_partner_id
         WHERE l.ig_id = ? ORDER BY l.created_at, l.id",
    )
    .bind(ig)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id, "name": p.name, "logo_key": p.logo_key, "description": p.description,
                "linkedin": p.linkedin, "github": p.github, "website": p.website, "instagram": p.instagram,
            })
        })
        .collect())
}

/// `GET public/ig/{pk}/`.
pub async fn detail(State(st): State<SiteState>, Path(pk): Path<String>) -> ApiResult<Response> {
    let (pool, media) = (&st.core.pool, &st.core.media);
    let ig: Option<IgRow> = sqlx::query_as(IG).bind(&pk).fetch_optional(pool).await?;
    let Some(ig) = ig else { return Err(ApiError::bad("Interest Group Not Found")) };
    let id = [ig.id.as_str()];
    let mut muids = people::muids_in(ig.leads.as_deref());
    muids.extend(people::muids_in(ig.thinktank.as_deref()));
    let members = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM user_ig_link WHERE ig_id = ? AND assignment_type = 'LEARNER' AND is_active = 1",
    )
    .bind(&ig.id)
    .fetch_one(pool);
    let (listed, mut mentors, mut projects, images, members, media_links, partners) = tokio::try_join!(
        people::by_muid(pool, media, &muids),
        people::mentors(pool, media, &id),
        projects::by_ig(pool, media, &id),
        platform::ig_media::load(pool, media, &id),
        members,
        media_links(pool, &ig.id, Utc::now().date_naive()),
        partners(pool, &ig.id),
    )?;
    let images = images.get(&ig.id);
    let sponsored = ig.sponsor_status.as_deref() == Some("approved") && ig.sponsor_company_id.is_some();
    let body = json!({
        "id": ig.id,
        "name": ig.name,
        "resource": ig.resource,
        "about": ig.about,
        "prerequisites": people::json_text(ig.prerequisites.as_deref()),
        "career_opportunities": people::json_text(ig.career_opportunities.as_deref()),
        "top_blogs": people::json_text(ig.top_blogs.as_deref()),
        "people_to_follow": people::json_text(ig.people_to_follow.as_deref()),
        "leads": people::people_field(ig.leads.as_deref(), &listed),
        "mentors": mentors.remove(&ig.id).unwrap_or_default(),
        "thinktank": people::people_field(ig.thinktank.as_deref(), &listed),
        "office_hours": ig.office_hours,
        "icon_media_id": images.icon_media_id,
        "cover_media_id": images.cover_media_id,
        "icon_image": images.icon_image,
        "cover_image": images.cover_image,
        "code": ig.code,
        "category": ig.category,
        "status": ig.status,
        "members": members,
        "media_content_links": media_links,
        "is_sponsored": sponsored,
        "sponsor_company_name": if sponsored { ig.sponsor_name } else { None },
        "sponsor_company_logo": if sponsored { ig.sponsor_logo } else { None },
        "community_partners": partners,
        "updated_by": ig.updated_by,
        "updated_at": drf_datetime(ig.updated_at),
        "created_by": ig.created_by,
        "created_at": drf_datetime(ig.created_at),
        "impact_projects": projects.remove(&ig.id).unwrap_or_default(),
    });
    Ok(envelope::ok(&json!({ "interestGroup": body })))
}
