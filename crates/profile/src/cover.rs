//! `cover-pic/`: GET, POST (multipart field `cover`) and DELETE (login).
//!
//! With the media worker set (the five `MEDIA_*` settings, ADR 0015) a new
//! cover goes to R2: the API makes a `user_cover` upload and its grant,
//! commits, sends the bytes to the worker as a browser would, then attaches
//! the stored image in a second transaction (the old cover's image is
//! released) and deletes any cover file on disk. A failed send leaves the
//! upload to expire. The bytes must be a JPEG, PNG or WebP image there (the
//! worker takes no GIF). Every cover link is the R2 image, else the disk
//! file, else null.
//!
//! Without the worker, covers stay on disk as `user/cover/<id>.png`.
//! Django trusted the client's content type and saved any bytes, and
//! replaced the file by deleting it first (a reader could see no cover in
//! between). Here the bytes must be a PNG, JPEG, GIF or WebP image, and the
//! new file is renamed over the old one.

use std::collections::HashMap;

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::media::{MAX_PICTURE, Picture, PictureTexts, check_worker_picture, picture_upload, uploaded_file};
use platform::media_attach::{self, AttachError, USER_COVER};
use platform::media_worker::{MediaWorker, PutError};
use platform::{ApiError, ApiResult, Core, envelope};
use serde_json::json;

use crate::ProfileState;
use crate::users::NO_USER;

/// Largest cover accepted (5 MB, as Django).
pub const MAX_COVER: usize = MAX_PICTURE;
/// The route's refusals (Django's texts; the size cap is ours).
pub const TEXTS: PictureTexts = PictureTexts {
    missing: "No cover image provided",
    not_image: "Expected an image file",
    too_big: "Cover image must be under 5 MB",
};

/// Request body limit for the route: room for the 400 answer up to 8 MiB.
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;

async fn user_exists(st: &ProfileState, user_id: &str) -> ApiResult<()> {
    if platform::db::is_active(&st.core.pool, user_id).await? { Ok(()) } else { Err(ApiError::bad(NO_USER)) }
}

/// The R2 cover link of each of `ids` that has one, by user id, in one
/// query; none when the media worker is not set.
pub async fn r2_covers(core: &Core, ids: &[String]) -> ApiResult<HashMap<String, String>> {
    if core.media_worker.is_none() || ids.is_empty() {
        return Ok(HashMap::new());
    }
    let found = media_attach::first_images(&core.pool, &USER_COVER, ids).await?;
    Ok(found.into_iter().map(|(id, media)| (id, core.media.asset_url(&media))).collect())
}

/// The cover links of `ids`, in order: the R2 image, else the disk file,
/// else none. One query and one file pass for the whole list.
pub async fn urls(core: &Core, ids: Vec<String>) -> ApiResult<Vec<Option<String>>> {
    let r2 = r2_covers(core, &ids).await?;
    let rest: Vec<String> = ids.iter().filter(|id| !r2.contains_key(*id)).cloned().collect();
    let disk: HashMap<String, Option<String>> =
        rest.iter().cloned().zip(core.media.urls(Picture::Cover, rest.clone()).await).collect();
    Ok(ids.iter().map(|id| r2.get(id).cloned().or_else(|| disk.get(id).cloned().flatten())).collect())
}

/// `GET cover-pic/`: `{"cover_pic": url | null}`.
pub async fn get_cover(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    user_exists(&st, user.id()).await?;
    let url = urls(&st.core, vec![user.id().to_owned()]).await?.pop().flatten();
    Ok(envelope::ok(&json!({"cover_pic": url})))
}

/// `POST cover-pic/`: stores the uploaded cover.
pub async fn upload(
    State(st): State<ProfileState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    if let Some(worker) = st.core.media_worker.clone() {
        return upload_r2(&st.core, &worker, user.id(), form).await;
    }
    let bytes = picture_upload(form, "cover", &TEXTS).await?;
    st.core.media.store_active(&st.core.pool, Picture::Cover, user.id(), &bytes, NO_USER).await?;
    Ok(envelope::ok(&json!({"cover_pic": st.core.media.url(Picture::Cover, user.id())})))
}

/// The worker's refusal of a cover as the route's own text; anything else
/// is a server error.
fn put_refusal(err: PutError) -> ApiError {
    match err {
        PutError::Refused(413) => ApiError::bad(TEXTS.too_big),
        PutError::Refused(400 | 415 | 422) => ApiError::bad(TEXTS.not_image),
        other => ApiError::internal(other),
    }
}

/// The cover sent to R2 through `worker` and attached to `user_id`.
async fn upload_r2(
    core: &Core,
    worker: &MediaWorker,
    user_id: &str,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    let (bytes, kind) = check_worker_picture(uploaded_file(form, "cover").await, &TEXTS)?;
    let grant = worker.create_uploads(&core.pool, &USER_COVER, user_id, 1).await?.pop();
    let grant = grant.ok_or_else(|| ApiError::internal(anyhow::anyhow!("no cover upload was made")))?;
    worker.put(&grant, kind, bytes).await.map_err(put_refusal)?;
    let mut tx = core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user_id).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    media_attach::set(&mut tx, &USER_COVER, user_id, &json!(grant.media_id), user_id).await.map_err(|e| match e {
        AttachError::Refused(why) => ApiError::internal(anyhow::anyhow!("the stored cover was not attached: {why}")),
        AttachError::Db(e) => e.into(),
    })?;
    tx.commit().await?;
    if let Err(e) = core.media.remove(Picture::Cover, user_id).await {
        tracing::warn!(error = %e, "cover-pic: the old cover file was not removed");
    }
    Ok(envelope::ok(&json!({"cover_pic": core.media.asset_url(&grant.media_id)})))
}

/// `DELETE cover-pic/`: removes the cover, from R2 and from disk.
pub async fn remove(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    user_exists(&st, user.id()).await?;
    let mut detached = false;
    if st.core.media_worker.is_some() {
        let mut tx = st.core.pool.begin().await?;
        if !platform::db::lock_user(&mut tx, user.id()).await?.is_active() {
            return Err(ApiError::bad(NO_USER));
        }
        detached = media_attach::clear_slot(&mut tx, &USER_COVER, user.id(), user.id()).await?;
        tx.commit().await?;
    }
    let removed = st.core.media.remove(Picture::Cover, user.id()).await.map_err(ApiError::internal)?;
    if detached || removed {
        Ok(envelope::ok_message("Cover image removed successfully"))
    } else {
        Err(ApiError::bad("No cover image found"))
    }
}
