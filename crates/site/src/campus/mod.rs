//! `GET public/campus-details/{college_code}/` (`college_details_views.py::CollegeDetailsAPI`):
//! a college's public page,
//! `{campus_details, top_learners, ig_details, lc_details}`. An unknown code
//! (or one that is not a College) is 400 `College not found`.
//!
//! Members are the users with a verified link to the college. Django ran
//! about 17 queries one after another and checked a file per picture; here
//! the college row comes first, then the sections run at the same time.
//! What differs from Django:
//! - the learner lists break ties on the older wallet, then the user id
//!   (W1-B17);
//! - `ig_details` counts each group's current members once each (W1-B42);
//! - lists without an order get one, and same-titled learning circles are
//!   no longer merged (W1-B44);
//! - revoked Campus Lead and execom role links are not shown (W1-B45);
//! - 60 requests a minute per client, keyed on the address the trusted
//!   proxy recorded (W1-B31).

pub mod parts;

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::{Duration, Utc};
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::media::Picture;
use platform::throttle::{Limiter, Rate};
use serde_json::{Map, Value, json};

use crate::SiteState;

/// The route's limiter (DRF `AnonRateThrottle`, `60/minute`), its rate multiplied by `factor`
/// (`Settings::throttle_factor`).
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("campus_details", Rate::per_minute(60).times(factor))
}

#[derive(sqlx::FromRow)]
struct College {
    id: String,
    title: String,
    code: String,
    cached_member_count: i64,
    /// Set when the college has a district with a zone.
    zone_id: Option<String>,
    zone_name: Option<String>,
    /// Colleges ranked ahead by the cached karma totals.
    ahead: i64,
}

/// `GET public/campus-details/{college_code}/`.
pub async fn details(
    State(st): State<SiteState>,
    ClientIp(ip): ClientIp,
    Path(code): Path<String>,
) -> ApiResult<Response> {
    st.campus.check(&ip.to_string())?;
    let pool = &st.core.pool;
    // `get_college_karma_rank`: the cached totals, refreshed every 15 minutes
    // by Django's scheduler; older colleges rank first on a tie.
    let college: Option<College> = sqlx::query_as(
        "SELECT o.id, o.title, o.code, o.cached_member_count, z.id AS zone_id, z.name AS zone_name,
                (SELECT COUNT(*) FROM organization a WHERE a.org_type = 'College' AND a.cached_member_count > 0
                   AND (a.cached_total_karma > o.cached_total_karma
                        OR (a.cached_total_karma = o.cached_total_karma AND a.created_at < o.created_at))) AS ahead
         FROM organization o LEFT JOIN district d ON d.id = o.district_id LEFT JOIN zone z ON z.id = d.zone_id
         WHERE o.code = ? AND o.org_type = 'College' ORDER BY o.id LIMIT 1",
    )
    .bind(&code)
    .fetch_optional(pool)
    .await?;
    let Some(c) = college else { return Err(ApiError::bad("College not found")) };
    let since = (Utc::now() - Duration::days(30)).naive_utc();
    let org = c.id.as_str();
    let ((members, karma, active), social, roles, learners, chapters, clusters, igs, circles) = tokio::try_join!(
        parts::totals(pool, org, since),
        parts::social_links(pool, org),
        parts::roles(pool, org),
        parts::top_learners(pool, org),
        parts::chapters(pool, org),
        parts::karma_by_cluster(pool, org),
        parts::ig_details(pool, org),
        parts::circles(pool, org),
    )?;
    let lead = roles.iter().find(|r| r.is_lead != 0);
    let execom: Vec<&parts::RoleRow> = roles.iter().filter(|r| r.is_execom != 0).collect();
    let mut ids: Vec<String> = learners.iter().map(|l| l.user_id.clone()).collect();
    ids.extend(lead.iter().chain(&execom).map(|r| r.user_id.clone()));
    let pics = st.core.media.urls(Picture::Profile, ids.clone()).await;
    let pic = |user: &str| ids.iter().position(|id| id == user).and_then(|i| pics[i].clone());

    let mut details = Map::new();
    details.insert("org_id".into(), json!(c.id));
    details.insert("college_name".into(), json!(c.title));
    details.insert("campus_code".into(), json!(c.code));
    // DRF leaves the key out when the college has no district or zone.
    if c.zone_id.is_some() {
        details.insert("campus_zone".into(), json!(c.zone_name));
    }
    let rank = (c.cached_member_count != 0).then_some(c.ahead + 1);
    let lead = lead.map(|r| {
        json!({ "user_id": r.user_id, "full_name": r.full_name, "muid": r.muid, "profile_pic": pic(&r.user_id), "role": r.title })
    });
    let execom: Vec<Value> = execom
        .iter()
        .map(|r| {
            json!({
                "id": r.id, "user_id": r.user_id, "full_name": r.full_name, "muid": r.muid,
                "profile_pic": pic(&r.user_id), "role_title": r.title, "ig_name": parts::execom_ig(&r.title),
            })
        })
        .collect();
    let top_10: Vec<Value> = learners
        .iter()
        .take(10)
        .zip(1..)
        .map(|(l, rank)| {
            json!({
                "rank": rank, "user_id": l.user_id, "full_name": l.full_name, "muid": l.muid,
                "profile_pic": pic(&l.user_id), "karma": l.karma,
            })
        })
        .collect();
    for (k, v) in [
        ("total_karma", json!(karma)),
        ("total_members", json!(members)),
        ("active_members", json!(active)),
        ("rank", json!(rank)),
        ("social_links", json!(social)),
        ("campus_lead", json!(lead)),
        ("execom", json!(execom)),
        ("top_10_campus_leaderboard", json!(top_10)),
        ("active_ig_chapters", json!(chapters)),
        ("karma_by_cluster", clusters),
    ] {
        details.insert(k.into(), v);
    }
    let top: Vec<Value> = learners
        .iter()
        .map(|l| json!({ "full_name": l.full_name, "muid": l.muid, "karma": l.karma, "profile_pic": pic(&l.user_id) }))
        .collect();
    Ok(envelope::ok(&json!({
        "campus_details": details,
        "top_learners": top,
        "ig_details": igs,
        "lc_details": circles,
    })))
}
