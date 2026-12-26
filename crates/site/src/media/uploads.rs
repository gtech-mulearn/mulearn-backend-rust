//! `POST media/uploads/` (Django `MediaUploadRequestAPI.post`): signed
//! grants to upload images to the media worker.
//!
//! Body `{purpose, target_id?, content_type, size_bytes}` for one image, or
//! `{purpose, target_id?, files: [{content_type, size_bytes}, ...]}`.
//! Answers `{uploads: [{media_id, upload_id, upload_url, upload_token,
//! expires_in, max_bytes}]}`; a one-image body also gets the first upload's
//! fields at the top level. A body that is not an object reads as one with
//! no purpose (W5-MDA-2).

use axum::extract::{Request, State};
use axum::response::Response;
use groups::access::IgRoles;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::multipart::read_files;
use platform::media_attach::{Purpose, UploadRule, purpose};
use platform::media_worker::check_files;
use platform::permission::{Access, Permission};
use serde_json::{Value, json};

use crate::SiteState;

/// The refusal when the caller may not upload for the purpose.
pub const NO_UPLOAD: &str = "You do not have permission to upload this image";

/// The record id a client named: none for `""` or null, else a string of
/// at most 64 characters.
///
/// ```
/// use serde_json::json;
/// use site::media::uploads::target_id;
/// assert_eq!(target_id(None).ok(), Some(None));
/// assert_eq!(target_id(Some(&json!(""))).ok(), Some(None));
/// assert_eq!(target_id(Some(&json!("ig-1"))).ok(), Some(Some("ig-1")));
/// assert!(target_id(Some(&json!(5))).is_err() && target_id(Some(&json!("x".repeat(65)))).is_err());
/// ```
pub fn target_id(value: Option<&Value>) -> Result<Option<&str>, ApiError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) if s.chars().count() <= 64 => Ok(Some(s)),
        Some(_) => Err(ApiError::bad("Invalid target_id")),
    }
}

/// The files of the body: the `files` list when the body names one, else
/// one file from the top-level fields.
fn files(body: &platform::form::Body) -> (bool, Value) {
    match body.get("files") {
        Some(list) => (false, list.clone()),
        None => (true, json!([{"content_type": body.get("content_type"), "size_bytes": body.get("size_bytes")}])),
    }
}

/// Whether `user` may upload for `purpose` on `target` (Django
/// `Purpose.can_upload`): for an interest group, its editors, or for a new
/// one whoever may create or request a group; for an owner purpose, the
/// caller's own record.
async fn may_upload(st: &SiteState, user: &AuthUser, purpose: &Purpose, target: Option<&str>) -> ApiResult<bool> {
    match (purpose.rule, target) {
        (UploadRule::Owner, target) => Ok(target.is_none_or(|t| t == user.id())),
        (UploadRule::IgImage, None) => {
            let permissions = &st.core.permissions;
            Ok(permissions.access(user, Permission::IgManage).await? == Access::Everywhere
                || permissions.access(user, Permission::IgRequest).await? == Access::Everywhere)
        }
        (UploadRule::IgImage, Some(id)) => {
            let code: Option<String> = sqlx::query_scalar("SELECT code FROM interest_group WHERE id = ?")
                .bind(id)
                .fetch_optional(&st.core.pool)
                .await?;
            let Some(code) = code else { return Ok(false) };
            Ok(IgRoles::load(&st.core.permissions, user.id()).await?.manages(&code))
        }
    }
}

/// `POST media/uploads/`.
///
/// # Errors
/// 400 with Django's texts, 403 [`NO_UPLOAD`].
pub async fn create(State(st): State<SiteState>, user: AuthUser, req: Request) -> ApiResult<Response> {
    let Some(worker) = st.core.media_worker.clone() else { return Err(ApiError::NotFound) };
    let (body, _) = read_files(req, &[]).await?;
    let purpose = body
        .get("purpose")
        .and_then(Value::as_str)
        .and_then(purpose)
        .ok_or_else(|| ApiError::bad("Unknown purpose"))?;
    let target = target_id(body.get("target_id"))?;
    if !may_upload(&st, &user, purpose, target).await? {
        return Err(ApiError::Forbidden(NO_UPLOAD.to_owned()));
    }
    let (single, files) = files(&body);
    let count = check_files(purpose, Some(&files)).map_err(ApiError::bad)?;
    let grants = worker.create_uploads(&st.core.pool, purpose, user.id(), count).await?;
    let mut response = json!({ "uploads": grants });
    if single
        && let Some(first) = response["uploads"][0].as_object().cloned()
        && let Some(top) = response.as_object_mut()
    {
        top.extend(first);
    }
    Ok(envelope::ok(&response))
}
