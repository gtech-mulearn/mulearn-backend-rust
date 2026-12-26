//! `user-profile/` (own, login) and `user-profile/{muid}/` (public).
//!
//! Django ran 8–11 queries per view, two of them scans of the whole wallet
//! table (rank, percentile) and one of the eligible-student set; p50 was
//! 1.7 s on 50,000 users. Here the per-user queries run concurrently and
//! rank and percentile are binary searches over the shared leaderboard
//! snapshot (at most one refresh interval old).

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::time::drf_datetime;
use platform::{ApiResult, envelope};
use serde::Serialize;
use serde_json::Value;
use sqlx::MySqlPool;

use crate::ProfileState;
use crate::karma;
use crate::users::{self, RoleLink};

/// The user columns the profile shows.
#[derive(Debug, sqlx::FromRow)]
struct UserCore {
    id: String,
    full_name: String,
    gender: Option<String>,
    muid: String,
    created_at: NaiveDateTime,
    karma: Option<i64>,
    wallet_updated: Option<NaiveDateTime>,
    wallet_created: Option<NaiveDateTime>,
    level_name: Option<String>,
    level_order: Option<i32>,
    grit: Option<i32>,
    is_public: Option<bool>,
}

const CORE: &str = concat!(
    "SELECT u.id, u.full_name, u.gender, u.muid, u.created_at,
       CAST(w.karma AS SIGNED) AS karma, w.updated_at AS wallet_updated, w.created_at AS wallet_created,
       lv.name AS level_name, lv.level_order, ll.grit, s.is_public
FROM `user` u
LEFT JOIN wallet w ON w.user_id = u.id
LEFT JOIN user_lvl_link ll ON ll.user_id = u.id
LEFT JOIN level lv ON lv.id = ll.level_id
LEFT JOIN user_settings s ON s.user_id = u.id
WHERE ",
    platform::active_user!(),
    " AND "
);

#[derive(Debug, sqlx::FromRow)]
struct OrgLink {
    id: String,
    code: String,
    title: String,
    org_type: String,
    district_id: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct IgLevel {
    id: String,
    name: String,
    level_order: i32,
}

#[derive(Serialize)]
struct RoleCheck<'a> {
    role: &'a str,
    is_verified: bool,
}

#[derive(Serialize)]
struct IgUnit {
    count: i32,
    unit: &'static str,
}

#[derive(Serialize)]
struct IgOut {
    id: String,
    name: String,
    karma: i64,
    selected: bool,
    level: IgUnit,
}

/// The response, in Django's field order.
#[derive(Serialize)]
struct ProfileOut<'a> {
    id: &'a str,
    joined: String,
    full_name: &'a str,
    gender: Option<&'a str>,
    muid: &'a str,
    roles: Vec<&'a str>,
    role_verification: Vec<RoleCheck<'a>>,
    lead_enabler_verified: bool,
    college_id: Option<&'a str>,
    college_code: Option<&'a str>,
    company_id: Option<&'a str>,
    company_name: Option<&'a str>,
    org_district_id: Option<&'a str>,
    karma: Option<i64>,
    rank: Option<u32>,
    karma_distribution: Value,
    level: Option<&'a str>,
    grit: Option<i32>,
    profile_pic: Option<String>,
    cover_pic: Option<String>,
    interest_groups: Vec<IgOut>,
    max_interest_groups: u8,
    is_public: Option<bool>,
    percentile: Value,
}

/// `GET user-profile/`: the caller's own profile.
pub async fn own(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    let core = sqlx::query_as::<_, UserCore>(sqlx::AssertSqlSafe(format!("{CORE}u.id = ?")))
        .bind(user.id())
        .fetch_optional(&st.core.pool)
        .await?
        .ok_or_else(users::invalid_muid)?;
    render(&st, core).await
}

/// `GET user-profile/{muid}/`: a public profile.
pub async fn public(State(st): State<ProfileState>, Path(muid): Path<String>) -> ApiResult<Response> {
    let core = sqlx::query_as::<_, UserCore>(sqlx::AssertSqlSafe(format!("{CORE}u.muid = ?")))
        .bind(&muid)
        .fetch_optional(&st.core.pool)
        .await?
        .ok_or_else(users::invalid_muid)?;
    if core.is_public != Some(true) {
        return Err(platform::ApiError::bad("Private Profile"));
    }
    render(&st, core).await
}

async fn org_links(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Vec<OrgLink>> {
    sqlx::query_as(
        "SELECT o.id, o.code, o.title, o.org_type, o.district_id FROM user_organization_link l
         JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type IN ('College', 'Company')
         ORDER BY l.created_at DESC, l.id DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

const SELECTED_IGS: &str = "SELECT ig_id FROM user_ig_link
    WHERE user_id = ? AND is_active = 1 AND assignment_type = 'LEARNER'";

async fn interest_groups(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Vec<IgOut>> {
    let levels = sqlx::query_as::<_, IgLevel>(sqlx::AssertSqlSafe(format!(
        "SELECT ig.id, ig.name, lv.level_order FROM user_ig_lvl_link l
         JOIN interest_group ig ON ig.id = l.ig_id
         JOIN level lv ON lv.id = l.level_id
         WHERE l.user_id = ? AND l.ig_id IN ({SELECTED_IGS})
         ORDER BY l.created_at, l.id"
    )))
    .bind(user_id)
    .bind(user_id)
    .fetch_all(pool);
    let karma = sqlx::query_as::<_, (String, i64)>(sqlx::AssertSqlSafe(format!(
        "SELECT t.ig_id, CAST(SUM(k.karma) AS SIGNED) FROM karma_activity_log k
         JOIN task_list t ON t.id = k.task_id
         WHERE k.user_id = ? AND k.appraiser_approved = 1 AND t.ig_id IN ({SELECTED_IGS})
         GROUP BY t.ig_id"
    )))
    .bind(user_id)
    .bind(user_id)
    .fetch_all(pool);
    let (levels, karma) = tokio::try_join!(levels, karma)?;
    let karma: std::collections::HashMap<String, i64> = karma.into_iter().collect();
    Ok(levels
        .into_iter()
        .map(|l| IgOut {
            karma: karma.get(&l.id).copied().unwrap_or(0),
            id: l.id,
            name: l.name,
            selected: true,
            level: IgUnit { count: l.level_order, unit: "level" },
        })
        .collect())
}

fn dedup_titles(links: &[RoleLink]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for l in links {
        if !out.contains(&l.title.as_str()) {
            out.push(&l.title);
        }
    }
    out
}

async fn render(st: &ProfileState, u: UserCore) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let media = &st.core.media;
    let (links, orgs, igs, distribution, snap, (profile_pic, disk_cover), mut r2_cover) = tokio::try_join!(
        async { users::role_links(pool, &u.id).await.map_err(platform::ApiError::from) },
        async { org_links(pool, &u.id).await.map_err(platform::ApiError::from) },
        async { interest_groups(pool, &u.id).await.map_err(platform::ApiError::from) },
        async { karma::distribution(pool, &u.id).await.map_err(platform::ApiError::from) },
        st.boards.get(),
        async { Ok(media.profile_and_cover(&u.id).await) },
        crate::cover::r2_covers(&st.core, std::slice::from_ref(&u.id)),
    )?;
    let cover_pic = r2_cover.remove(&u.id).or(disk_cover);
    let college = orgs.iter().find(|o| o.org_type == "College");
    let company = orgs.iter().find(|o| o.org_type == "Company");
    let wallet = karma::wallet_key(u.karma, u.wallet_updated, u.wallet_created);
    let out = ProfileOut {
        id: &u.id,
        joined: drf_datetime(u.created_at),
        full_name: &u.full_name,
        gender: u.gender.as_deref(),
        muid: &u.muid,
        roles: dedup_titles(&links),
        role_verification: links.iter().map(|l| RoleCheck { role: &l.title, is_verified: l.verified }).collect(),
        lead_enabler_verified: links.iter().any(|l| l.title == "Lead Enabler" && l.verified && l.is_active),
        college_id: college.map(|o| o.id.as_str()),
        college_code: college.map(|o| o.code.as_str()),
        company_id: company.map(|o| o.id.as_str()),
        company_name: company.map(|o| o.title.as_str()),
        org_district_id: college.or(company).and_then(|o| o.district_id.as_deref()),
        karma: u.karma,
        rank: karma::rank(&snap, &u.id, wallet, &links),
        karma_distribution: distribution,
        level: u.level_name.as_deref(),
        grit: u.grit,
        profile_pic,
        cover_pic,
        interest_groups: igs,
        max_interest_groups: platform::ig_limits::max_interest_groups(u.level_order),
        is_public: u.is_public,
        percentile: karma::percentile(&snap, u.karma.unwrap_or(0)),
    };
    Ok(envelope::ok(&out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_keep_first_seen_order() {
        let l = |t: &str| RoleLink { title: t.into(), verified: true, is_active: true };
        let links = [l("Student"), l("Mentor"), l("Student")];
        assert_eq!(dedup_titles(&links), vec!["Student", "Mentor"]);
    }
}
