//! `rank/{muid}/` and `permute/{muid}/` (Django's `UserRankAPI` and
//! `UserPermuteAPI`): public summaries of one profile, as
//! [ADR 0013](../../../docs/adr/0013-keep-share-rank-permute-qrcode-routes.md)
//! ports them.
//!
//! Both answer only for a public profile of an active user, as the other
//! muid routes do ("Invalid muid", "Private Profile"; `permute/` keeps
//! Django's "No user data available" for an unknown muid). B10: Django's
//! `rank/` answered 500 for a user with no wallet, listed every role link
//! and every group link, and neither route checked `is_public`; `permute/`
//! took a college in no fixed order.
//!
//! - `rank/`: `{full_name, role, rank, karma, interest_groups}`. `role` is
//!   the verified role titles, oldest first (`["Learner"]` when none);
//!   `rank` the profile's rank on the shared leaderboard snapshot
//!   ([`crate::karma::rank`], `null` without a wallet); `karma` the wallet's
//!   (0 without one); `interest_groups` the names of the active learner
//!   groups, oldest first.
//! - `permute/`: `{full_name, user_domains, college_name}`, the college the
//!   oldest College link names.

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::{ApiError, ApiResult, envelope};
use serde_json::json;
use sqlx::MySqlPool;

use crate::ProfileState;
use crate::karma;
use crate::users::{self, RoleLink};

/// `permute/`'s answer to an unknown muid (Django's).
pub const NO_USER: &str = "No user data available";

#[derive(sqlx::FromRow)]
struct Card {
    id: String,
    full_name: String,
    is_public: Option<bool>,
    karma: Option<i64>,
    wallet_updated: Option<NaiveDateTime>,
    wallet_created: Option<NaiveDateTime>,
}

/// An active user's card by muid, or `None`.
async fn card(pool: &MySqlPool, muid: &str) -> sqlx::Result<Option<Card>> {
    sqlx::query_as(concat!(
        "SELECT u.id, u.full_name, s.is_public, CAST(w.karma AS SIGNED) AS karma,
                w.updated_at AS wallet_updated, w.created_at AS wallet_created
         FROM `user` u
         LEFT JOIN user_settings s ON s.user_id = u.id
         LEFT JOIN wallet w ON w.user_id = u.id
         WHERE u.muid = ? AND ",
        platform::active_user!(),
        " ORDER BY s.id LIMIT 1"
    ))
    .bind(muid)
    .fetch_optional(pool)
    .await
}

/// The public card of `muid`, or the refusal: `unknown` for no such
/// active user, "Private Profile" when it is not public.
async fn public_card(pool: &MySqlPool, muid: &str, unknown: fn() -> ApiError) -> ApiResult<Card> {
    let found = card(pool, muid).await?.ok_or_else(unknown)?;
    if found.is_public != Some(true) {
        return Err(ApiError::bad("Private Profile"));
    }
    Ok(found)
}

/// The verified titles, first seen first; `["Learner"]` when there are none.
///
/// ```
/// use profile::card::shown_roles;
/// use profile::users::RoleLink;
/// let l = |t: &str, verified| RoleLink { title: t.into(), verified, is_active: true };
/// assert_eq!(shown_roles(&[l("Mentor", false), l("Student", true), l("Student", true)]), ["Student"]);
/// assert_eq!(shown_roles(&[l("Mentor", false)]), ["Learner"]);
/// ```
pub fn shown_roles(links: &[RoleLink]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for l in links.iter().filter(|l| l.verified) {
        if !out.contains(&l.title.as_str()) {
            out.push(&l.title);
        }
    }
    if out.is_empty() {
        out.push("Learner");
    }
    out
}

/// `GET rank/{muid}/`.
pub async fn rank(State(st): State<ProfileState>, Path(muid): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let c = public_card(pool, &muid, users::invalid_muid).await?;
    let groups = sqlx::query_scalar::<_, String>(
        "SELECT ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
         WHERE l.user_id = ? AND l.is_active = 1 AND l.assignment_type = 'LEARNER'
         ORDER BY l.created_at, l.id",
    )
    .bind(&c.id)
    .fetch_all(pool);
    let (links, groups, snap) = tokio::try_join!(
        async { users::role_links(pool, &c.id).await.map_err(ApiError::from) },
        async { groups.await.map_err(ApiError::from) },
        st.boards.get(),
    )?;
    let wallet = karma::wallet_key(c.karma, c.wallet_updated, c.wallet_created);
    Ok(envelope::ok(&json!({
        "full_name": c.full_name,
        "role": shown_roles(&links),
        // No wallet, no rank (ADR 0013), even for a student the board
        // counts at karma 0; the profile pages keep that board position.
        "rank": wallet.and_then(|w| karma::rank(&snap, &c.id, Some(w), &links)),
        "karma": c.karma.unwrap_or(0),
        "interest_groups": groups,
    })))
}

/// `GET permute/{muid}/`.
pub async fn permute(State(st): State<ProfileState>, Path(muid): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let c = public_card(pool, &muid, || ApiError::bad(NO_USER)).await?;
    let college = sqlx::query_scalar::<_, String>(
        "SELECT o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type = 'College' ORDER BY l.created_at, l.id LIMIT 1",
    )
    .bind(&c.id)
    .fetch_optional(pool);
    let (college, (domains, _)) = tokio::try_join!(async { college.await.map_err(ApiError::from) }, async {
        ::users::info::domains_and_goals(pool, &c.id).await.map_err(ApiError::from)
    },)?;
    Ok(envelope::ok(&json!({"full_name": c.full_name, "user_domains": domains, "college_name": college})))
}
