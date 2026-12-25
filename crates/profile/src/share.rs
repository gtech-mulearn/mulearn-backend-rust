//! Profile sharing as [ADR 0013](../../../docs/adr/0013-keep-share-rank-permute-qrcode-routes.md)
//! ports it (Django's `ShareUserProfileAPI` and `QrcodeRetrieveAPI`):
//!
//! | Route | Method | Access | Answer |
//! |---|---|---|---|
//! | `share-user-profile/` | GET | login | the caller's `{is_public, profile_url}` |
//! | `share-user-profile/{uuid}/` | GET | login | the profile's QR code, a PNG |
//! | `share-user-profile/{uuid}/` | PUT | the profile's owner | the privacy toggle ([`crate::account::share`]) |
//! | `qrcode-get/{uuid}/` | GET | anyone | `{profile_pic}` |
//!
//! B9: Django's QR route encoded the caller's id instead of the profile's
//! link, fetched a logo over the network and wrote the image into the media
//! folder, answering only a message. Here the code holds the profile's link
//! (`{FR_DOMAIN_NAME}/profile/{muid}`), is drawn in memory
//! ([`platform::qr`]) and is the answer. The caller's own profile is always
//! shown; anyone else's only when it is public and its owner active. A
//! missing settings row is private everywhere (Django's GET 500ed on it).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::qr::{Ecc, QrCode};
use platform::{ApiError, ApiResult, envelope};
use serde_json::json;
use sqlx::MySqlPool;

use crate::ProfileState;
use crate::users::{self, NO_USER};

/// The answer to a PUT on another user's uuid.
pub const NOT_YOURS: &str = "You can only change your own profile's sharing.";
/// Django's answer to an unknown uuid on `qrcode-get/`.
pub const UNKNOWN_UUID: &str = "The given UUID seems to be invalid";
/// Pixels per QR module.
pub const SCALE: usize = 10;
/// Light modules around the code.
pub const BORDER: usize = 4;

/// A profile's public link.
///
/// ```
/// assert_eq!(profile::share::profile_url("https://app.mulearn.org", "a@mulearn"), "https://app.mulearn.org/profile/a@mulearn");
/// ```
pub fn profile_url(fr_domain: &str, muid: &str) -> String {
    format!("{fr_domain}/profile/{muid}")
}

/// Whether `viewer` may see the profile `owner`, public or not.
///
/// ```
/// use profile::share::visible;
/// assert!(visible("me", "me", Some(false)));
/// assert!(visible("me", "you", Some(true)));
/// assert!(!visible("me", "you", Some(false)));
/// assert!(!visible("me", "you", None), "no settings row is private");
/// ```
pub fn visible(viewer: &str, owner: &str, is_public: Option<bool>) -> bool {
    viewer == owner || is_public == Some(true)
}

/// An active user's muid and sharing flag, by id.
async fn sharing(pool: &MySqlPool, id: &str) -> sqlx::Result<Option<(String, Option<bool>)>> {
    sqlx::query_as(concat!(
        "SELECT u.muid, s.is_public FROM `user` u LEFT JOIN user_settings s ON s.user_id = u.id
         WHERE u.id = ? AND ",
        platform::active_user!(),
        " ORDER BY s.id LIMIT 1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `GET share-user-profile/`.
pub async fn own(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    let (muid, is_public) = sharing(&st.core.pool, user.id()).await?.ok_or_else(|| ApiError::bad(NO_USER))?;
    let url = profile_url(&st.core.settings.fr_domain_name, &muid);
    Ok(envelope::ok(&json!({"is_public": is_public == Some(true), "profile_url": url})))
}

/// `GET share-user-profile/{uuid}/`: `image/png`.
pub async fn qr(State(st): State<ProfileState>, user: AuthUser, Path(uuid): Path<String>) -> ApiResult<Response> {
    let (muid, is_public) = sharing(&st.core.pool, &uuid).await?.ok_or_else(users::invalid_muid)?;
    if !visible(user.id(), &uuid, is_public) {
        return Err(ApiError::bad("Private Profile"));
    }
    let url = profile_url(&st.core.settings.fr_domain_name, &muid);
    let code = QrCode::encode(url.as_bytes(), Ecc::Medium)
        .map_err(|_| ApiError::internal(anyhow::anyhow!("profile link too long")))?;
    Ok(([(header::CONTENT_TYPE, "image/png")], code.png(SCALE, BORDER)).into_response())
}

/// `PUT share-user-profile/{uuid}/`: the caller's own toggle, 403 for
/// anyone else's uuid.
pub async fn put(
    st: State<ProfileState>,
    user: AuthUser,
    Path(uuid): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    if uuid != user.id() {
        return Err(ApiError::Forbidden(NOT_YOURS.to_owned()));
    }
    crate::account::share(st, user, headers, body).await
}

/// `GET qrcode-get/{uuid}/`: a public profile's picture link.
pub async fn picture(State(st): State<ProfileState>, Path(uuid): Path<String>) -> ApiResult<Response> {
    let (_, is_public) =
        sharing(&st.core.pool, &uuid).await?.ok_or_else(|| ApiError::bad_response(json!(UNKNOWN_UUID)))?;
    if is_public != Some(true) {
        return Err(ApiError::bad("Private Profile"));
    }
    let pic = st.core.media.url_if_exists(platform::media::Picture::Profile, &uuid).await;
    Ok(envelope::ok(&json!({"profile_pic": pic})))
}
