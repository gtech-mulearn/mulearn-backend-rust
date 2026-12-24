//! A user's holdings: the public `list/user/{muid}/` and the holder's own
//! `issue-vc/`.
//!
//! The public list answers a private or suspended profile as an unknown
//! one (ADR 0033, Q14, W2-IGA-48), leaves out the internal `user_id`, and
//! shows a `vc_url` only when it is a link from the credential issuer.
//! `issue-vc/` keeps only such links, so a holder can no longer present
//! any URL as their credential (Q10, W2-IGA-45), and checks the column's
//! length (W2-IGA-39). It first locks the caller's row, as every write of a
//! user's holdings does (ADR 0017, W2-IGA-68).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::py;
use serde_json::{Value, json};

use crate::AchievementsState;
use crate::achievement::media_path;

/// Django's answer for an unknown muid (its 404 fell into a bare `except`).
pub const NO_PROFILE: &str = "An unexpected error occurred.";
/// Refusal of a credential link from anywhere but the issuer.
pub const NOT_ISSUER: &str = "VC URL must be a credential link from the issuer";
/// `user_achievements_log.vc_url` is `varchar(100)`.
pub const VC_URL_MAX: usize = 100;
/// Users whose holdings anyone may see (`u` is `user`): active, with a
/// public profile (their first settings row).
pub const PUBLIC: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND (SELECT s.is_public FROM user_settings s WHERE s.user_id = u.id ORDER BY s.id LIMIT 1)";

/// The host of an `https://` link: lower case, without a port, `None` for
/// other schemes and for links naming a user (`https://issuer@evil`).
///
/// ```
/// use achievements::holders::https_host;
/// assert_eq!(https_host("https://VC.example:443/c/1?x").as_deref(), Some("vc.example"));
/// assert_eq!(https_host("HTTPS://vc.example"), Some("vc.example".into()));
/// assert_eq!(https_host("http://vc.example/c"), None);
/// assert_eq!(https_host("https://vc.example@evil.example/c"), None);
/// assert_eq!(https_host("https:///c"), None);
/// ```
pub fn https_host(url: &str) -> Option<String> {
    let scheme = url.get(..8)?;
    if !scheme.eq_ignore_ascii_case("https://") {
        return None;
    }
    let rest = &url[8..];
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.contains('@') || authority.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let host = authority.split(':').next().unwrap_or_default();
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Whether `url` is a link from the issuer at `issuer` (its base URL).
///
/// ```
/// use achievements::holders::from_issuer;
/// assert!(from_issuer("https://vc.example/cred/1", Some("https://vc.example/api")));
/// assert!(!from_issuer("https://evil.example/cred/1", Some("https://vc.example")));
/// assert!(!from_issuer("https://vc.example.evil.example/c", Some("https://vc.example")));
/// assert!(!from_issuer("https://vc.example/c", None));
/// ```
pub fn from_issuer(url: &str, issuer: Option<&str>) -> bool {
    let wanted = issuer.and_then(https_host);
    wanted.is_some() && https_host(url) == wanted
}

#[derive(sqlx::FromRow)]
struct HoldingRow {
    id: String,
    is_issued: bool,
    vc_url: Option<String>,
    achievement_id: String,
    name: String,
    description: String,
    icon: Option<String>,
    level_id: Option<String>,
    tags: platform::json_text::JsonText,
    template_id: Option<String>,
}

/// `GET achievement/list/user/{muid}/` (public).
pub async fn public_list(State(st): State<AchievementsState>, Path(muid): Path<String>) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let sql = format!("SELECT u.id FROM `user` u WHERE u.muid = ? AND {PUBLIC} LIMIT 1");
    let user: Option<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&muid).fetch_optional(&mut *conn).await?;
    let Some(user) = user else { return Err(ApiError::bad(NO_PROFILE)) };
    let rows: Vec<HoldingRow> = sqlx::query_as(
        "SELECT l.id, l.is_issued, l.vc_url, a.id AS achievement_id, a.name, a.description, a.icon, a.level_id, CAST(a.tags AS CHAR) AS tags,
                a.template_id
         FROM user_achievements_log l JOIN achievement a ON a.id = l.achievement_id
         WHERE l.user_id = ? ORDER BY l.created_at, l.id",
    )
    .bind(&user)
    .fetch_all(&mut *conn)
    .await?;
    let issuer = st.core.settings.qseverse_base_url.as_deref();
    let data: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let vc_url = r.vc_url.filter(|u| u.is_empty() || from_issuer(u, issuer));
            json!({
                "id": r.id,
                "achievement": {
                    "id": r.achievement_id,
                    "achievement_name": r.name,
                    "description": r.description,
                    "icon": r.icon,
                    "icon_url": media_path(r.icon.as_deref()),
                    "level_id": r.level_id,
                    "tags": r.tags.0,
                    "template_id": r.template_id,
                },
                "is_issued": r.is_issued,
                "vc_url": vc_url,
            })
        })
        .collect();
    Ok(envelope::ok(&data))
}

/// Why a credential link is refused.
///
/// ```
/// use achievements::holders::{NOT_ISSUER, vc_refusal};
/// let long = format!("https://vc.example/{}", "a".repeat(90));
/// assert_eq!(vc_refusal("https://vc.example/c/1", Some("https://vc.example")), None);
/// assert_eq!(vc_refusal("https://evil.example/c/1", Some("https://vc.example")).as_deref(), Some(NOT_ISSUER));
/// assert_eq!(vc_refusal(&long, Some("https://vc.example")).as_deref(), Some("VC URL must be at most 100 characters"));
/// ```
pub fn vc_refusal(url: &str, issuer: Option<&str>) -> Option<String> {
    if !from_issuer(url, issuer) {
        return Some(NOT_ISSUER.to_owned());
    }
    (url.chars().count() > VC_URL_MAX).then(|| format!("VC URL must be at most {VC_URL_MAX} characters"))
}

/// `POST achievement/issue-vc/`: the caller records the credential of an
/// achievement they hold, once.
pub async fn issue_vc(
    State(st): State<AchievementsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let Some(achievement) = body.truthy("achievement_id").map(py::to_str) else {
        return Err(ApiError::bad("Achievement ID is required"));
    };
    let Some(vc_url) = body.truthy("vc_url").map(py::to_str) else {
        return Err(ApiError::bad("VC URL is required"));
    };
    if let Some(text) = vc_refusal(&vc_url, st.core.settings.qseverse_base_url.as_deref()) {
        return Err(ApiError::bad(text));
    }
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(crate::board::NO_USER));
    }
    let current: Option<Option<String>> = sqlx::query_scalar(
        "SELECT vc_url FROM user_achievements_log WHERE user_id = ? AND achievement_id = ? ORDER BY created_at, id
         LIMIT 1 FOR UPDATE",
    )
    .bind(user.id())
    .bind(&achievement)
    .fetch_optional(&mut *tx)
    .await?;
    match current {
        None => return Err(ApiError::bad("Achievement record not found")),
        Some(Some(url)) if !url.is_empty() => return Err(ApiError::bad("This achievement has already been issued")),
        Some(_) => {}
    }
    sqlx::query("UPDATE user_achievements_log SET is_issued = 1, vc_url = ? WHERE user_id = ? AND achievement_id = ?")
        .bind(&vc_url)
        .bind(user.id())
        .bind(&achievement)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Achievement issued successfully"))
}
