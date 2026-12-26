//! `GET public/external/user/?muid=` (`external_api_views.py::ExternalUserDetailsAPI`):
//! a public profile card for other websites,
//! `{full_name, muid, interest_groups, organizations, profile_pic, karma}`.
//!
//! - No `muid` (or an empty one): 400 `muid parameter is required`.
//! - No active user with that μID, or a private profile (no settings row
//!   counts as private): 404 `User not found`. Django answered 403 for a
//!   private profile, which told callers the μID exists
//!   ([ADR 0033](../../../docs/adr/0033-private-profiles-on-public-reads.md)).
//! - `interest_groups` are `[{id, name}]` of the groups the user is in now
//!   (W1-B42), `organizations` `[{id, title, code, org_type}]` of every
//!   organisation link, both ordered by the link's id (Django set no order).
//! - `karma` is the wallet's, `null` without one.
//!
//! 100 requests a minute per client, every answer counted, with Django's
//! 429 text. The client is the address the trusted proxy recorded (W1-B31);
//! the count cannot fail (W1-B24).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::media::Picture;
use platform::pagination::query_last;
use platform::throttle::{Limiter, Rate};
use serde_json::{Value, json};

use crate::SiteState;

/// Requests a client may make per minute.
pub const PER_MINUTE: u32 = 100;

/// The route's limiter, its rate multiplied by `factor` (`Settings::throttle_factor`).
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("external_user", Rate::per_minute(PER_MINUTE).times(factor))
}

#[derive(sqlx::FromRow)]
struct Card {
    id: String,
    full_name: String,
    muid: String,
    karma: Option<i64>,
    is_public: Option<bool>,
}

fn not_found() -> ApiError {
    ApiError::Missing("User not found".into())
}

/// `GET public/external/user/`.
pub async fn user(State(st): State<SiteState>, ClientIp(ip): ClientIp, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.external.take(&ip.to_string()).map_err(|wait| ApiError::Limited {
        text: format!("Rate limit exceeded. Maximum {PER_MINUTE} requests per minute allowed."),
        wait,
    })?;
    let Some(muid) = query_last(raw.as_deref(), "muid").filter(|m| !m.is_empty()) else {
        return Err(ApiError::bad("muid parameter is required"));
    };
    let pool = &st.core.pool;
    let card: Option<Card> = sqlx::query_as(concat!(
        "SELECT u.id, u.full_name, u.muid, w.karma, s.is_public FROM `user` u
             LEFT JOIN wallet w ON w.user_id = u.id LEFT JOIN user_settings s ON s.user_id = u.id
             WHERE u.muid = ? AND ",
        platform::active_user!(),
        " ORDER BY u.id LIMIT 1"
    ))
    .bind(&muid)
    .fetch_optional(pool)
    .await?;
    let card = card.filter(|c| c.is_public == Some(true)).ok_or_else(not_found)?;
    let igs = sqlx::query_as::<_, (String, String)>(
        "SELECT ig.id, ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
         WHERE l.user_id = ? AND l.is_active = 1 ORDER BY l.id",
    )
    .bind(&card.id)
    .fetch_all(pool);
    let orgs = sqlx::query_as::<_, (String, String, Option<String>, Option<String>)>(
        "SELECT o.id, o.title, o.code, o.org_type FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? ORDER BY l.id",
    )
    .bind(&card.id)
    .fetch_all(pool);
    let (igs, orgs, pic) = tokio::join!(igs, orgs, st.core.media.url_if_exists(Picture::Profile, &card.id));
    let igs: Vec<Value> = igs?.into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect();
    let orgs: Vec<Value> = orgs?
        .into_iter()
        .map(|(id, title, code, org_type)| json!({ "id": id, "title": title, "code": code, "org_type": org_type }))
        .collect();
    Ok(envelope::ok(&json!({
        "full_name": card.full_name,
        "muid": card.muid,
        "interest_groups": igs,
        "organizations": orgs,
        "profile_pic": pic,
        "karma": card.karma,
    })))
}
