//! `GET public/profile-pic/{muid}/` (`common_views.py::UserProfilePicAPI`):
//! `{image}`, the picture URL or `null`; 400 "User not found".
//!
//! The picture is shown whether or not the profile is public
//! ([ADR 0033](../../../docs/adr/0033-private-profiles-on-public-reads.md)).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::envelope::{self, ApiError, ApiResult};
use platform::media::Picture;
use serde_json::json;

use crate::SiteState;

/// `GET public/profile-pic/{muid}/`.
pub async fn profile_pic(State(st): State<SiteState>, Path(muid): Path<String>) -> ApiResult<Response> {
    // `.first()` on an unordered queryset orders by primary key.
    let id: Option<String> = sqlx::query_scalar("SELECT id FROM `user` WHERE muid = ? ORDER BY id LIMIT 1")
        .bind(&muid)
        .fetch_optional(&st.core.pool)
        .await?;
    let Some(id) = id else { return Err(ApiError::bad("User not found")) };
    let image = st.core.media.url_if_exists(Picture::Profile, &id).await;
    Ok(envelope::ok(&json!({ "image": image })))
}
