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

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::{Duration, Utc};
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::media::Picture;
use platform::throttle::{Limiter, Rate};
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use self::parts::{College, Learner, RoleRow};
use crate::SiteState;

/// The route's limiter (DRF `AnonRateThrottle`, `60/minute`), its rate multiplied by `factor`
/// (`Settings::throttle_factor`).
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("campus_details", Rate::per_minute(60).times(factor))
}

/// Profile pictures of the people on the page, by user id.
type Pictures = HashMap<String, Option<String>>;

/// Every section of one college's page, loaded at the same time.
struct Sections {
    totals: (i64, i64, i64),
    social: Vec<Value>,
    roles: Vec<RoleRow>,
    learners: Vec<Learner>,
    chapters: Vec<Value>,
    clusters: Value,
    igs: Vec<Value>,
    circles: Vec<Value>,
}

impl Sections {
    async fn load(pool: &MySqlPool, org: &str) -> sqlx::Result<Self> {
        let since = (Utc::now() - Duration::days(30)).naive_utc();
        let (totals, social, roles, learners, chapters, clusters, igs, circles) = tokio::try_join!(
            parts::totals(pool, org, since),
            parts::social_links(pool, org),
            parts::roles(pool, org),
            parts::top_learners(pool, org),
            parts::chapters(pool, org),
            parts::karma_by_cluster(pool, org),
            parts::ig_details(pool, org),
            parts::circles(pool, org),
        )?;
        Ok(Self { totals, social, roles, learners, chapters, clusters, igs, circles })
    }

    /// The Campus Lead shown: the first active lead link.
    fn lead(&self) -> Option<&RoleRow> {
        self.roles.iter().find(|r| r.is_lead != 0)
    }

    fn execom(&self) -> impl Iterator<Item = &RoleRow> {
        self.roles.iter().filter(|r| r.is_execom != 0)
    }

    /// Everyone whose picture the page shows.
    fn people(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.learners.iter().map(|l| l.user_id.clone()).collect();
        ids.extend(self.lead().into_iter().chain(self.execom()).map(|r| r.user_id.clone()));
        ids
    }

    /// `campus_details`, keys in Django's order.
    fn campus_details(&self, c: &College, pics: &Pictures) -> Map<String, Value> {
        let pic = |user: &str| pics.get(user).cloned().flatten();
        let (members, karma, active) = self.totals;
        let mut details = Map::new();
        details.insert("org_id".into(), json!(c.id));
        details.insert("college_name".into(), json!(c.title));
        details.insert("campus_code".into(), json!(c.code));
        // DRF leaves the key out when the college has no district or zone.
        if c.zone_id.is_some() {
            details.insert("campus_zone".into(), json!(c.zone_name));
        }
        let rank = (c.cached_member_count != 0).then_some(c.ahead + 1);
        let lead = self.lead().map(|r| {
            json!({ "user_id": r.user_id, "full_name": r.full_name, "muid": r.muid, "profile_pic": pic(&r.user_id), "role": r.title })
        });
        let execom: Vec<Value> = self
            .execom()
            .map(|r| {
                json!({
                    "id": r.id, "user_id": r.user_id, "full_name": r.full_name, "muid": r.muid,
                    "profile_pic": pic(&r.user_id), "role_title": r.title, "ig_name": parts::execom_ig(&r.title),
                })
            })
            .collect();
        let top_10: Vec<Value> = self
            .learners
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
            ("social_links", json!(self.social)),
            ("campus_lead", json!(lead)),
            ("execom", json!(execom)),
            ("top_10_campus_leaderboard", json!(top_10)),
            ("active_ig_chapters", json!(self.chapters)),
            ("karma_by_cluster", self.clusters.clone()),
        ] {
            details.insert(k.into(), v);
        }
        details
    }

    fn top_learners(&self, pics: &Pictures) -> Vec<Value> {
        self.learners
            .iter()
            .map(|l| {
                let pic = pics.get(&l.user_id).cloned().flatten();
                json!({ "full_name": l.full_name, "muid": l.muid, "karma": l.karma, "profile_pic": pic })
            })
            .collect()
    }
}

/// `GET public/campus-details/{college_code}/`.
pub async fn details(
    State(st): State<SiteState>,
    ClientIp(ip): ClientIp,
    Path(code): Path<String>,
) -> ApiResult<Response> {
    st.campus.check(&ip.to_string())?;
    let pool = &st.core.pool;
    let Some(c) = parts::college(pool, &code).await? else { return Err(ApiError::bad("College not found")) };
    let sections = Sections::load(pool, &c.id).await?;
    let people = sections.people();
    let urls = st.core.media.urls(Picture::Profile, people.clone()).await;
    let pics: Pictures = people.into_iter().zip(urls).collect();
    Ok(envelope::ok(&json!({
        "campus_details": sections.campus_details(&c, &pics),
        "top_learners": sections.top_learners(&pics),
        "ig_details": sections.igs,
        "lc_details": sections.circles,
    })))
}
