//! `profile/update/`: the caller's profile picture.
//!
//! POST stores the multipart file `profile` as `user/profile/<id>.png`. The
//! user comes from the token only (Django's H10 fix); a body `user_id` is
//! ignored. The file must be a PNG, JPEG, GIF or WebP image of at most 5 MB
//! and replaces the old one by a rename (W2-USR-18): Django deleted the old
//! file first, had no size cap and let Pillow accept any format it reads.
//! The file is stored under the account's row lock, so an erasure running
//! at the same time never finds it put back after it hid it (W2-USR-36).
//!
//! PATCH only asks the Discord bot to sync the avatar, as Django does.

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::media::{Picture, PictureTexts, picture_upload};
use platform::{ApiResult, envelope};
use serde_json::json;

use crate::UsersState;
use crate::info::NO_USER;

/// The route's refusals (Django's texts; the size cap is ours).
pub const TEXTS: PictureTexts = PictureTexts {
    missing: "No profile picture",
    not_image: "Expected an image",
    too_big: "Profile picture must be under 5 MB",
};

/// Request body limit: room for the 400 answer up to 8 MiB.
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;

/// Success message of PATCH.
pub const SYNCED: &str = "Successfully updated";

/// `POST profile/update/`.
pub async fn upload(
    State(st): State<UsersState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    let bytes = picture_upload(form, "profile", &TEXTS).await?;
    st.core.media.store_active(&st.core.pool, Picture::Profile, user.id(), &bytes, NO_USER).await?;
    Ok(envelope::ok(&json!({"user_id": user.id(), "profile_pic": st.core.media.url(Picture::Profile, user.id())})))
}

/// `PATCH profile/update/`: `user-profile<|=|>update<|=|><id>` to the bot.
pub async fn discord_sync(State(st): State<UsersState>, user: AuthUser) -> Response {
    st.core.webhooks.general_update("user-profile", "update", &[user.id()]);
    envelope::ok_message(SYNCED)
}
