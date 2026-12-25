//! Comics (`comic/comic_views.py`): the list and detail anyone may read,
//! Admin creation, edits by the creator and editors, and the creator's
//! lifecycle steps.
//!
//! | Route (`muComics/comics/…`) | Methods | Access |
//! |---|---|---|
//! | `` | GET; POST | anyone (H-Q8); Admins |
//! | `{comic_id}/` | GET; PATCH; DELETE | anyone (H-Q8); creator or editor; creator or Admins |
//! | `{comic_id}/publish/`, `archive/`, `unarchive/` | POST | creator or Admins (H-Q5) |
//!
//! - Drafts and archived comics are shown to their creator, editors and
//!   Admins only (H-Q8, W4-MUC-2); [`read`].
//! - Slugs follow [`crate::slug`] (W4-MUC-8); covers are the caller's own
//!   uploads (W4-MUC-3); [`form`], [`write`].
//! - Admins pass every step Django left to the creator (H-Q5, W4-MUC-11);
//!   [`lifecycle`], [`write::remove`].

pub mod form;
pub mod lifecycle;
pub mod read;
pub mod render;
pub mod write;

use axum::Router;
use axum::extract::Request;
use axum::routing::{get, post};
use platform::envelope::{ApiError, ApiResult};
use platform::form::Body;
use platform::form::multipart::read_files;

use crate::{ComicsState, PREFIX};

/// Django's answer for a missing, deleted or hidden comic (400).
pub const NOT_FOUND: &str = "Comic not found.";

/// Django's answer to a write without a login on a public route.
pub const NO_LOGIN: &str = "Authentication credentials were not provided.";

/// The routes of comics and their lifecycle steps.
pub(crate) fn routes() -> Router<ComicsState> {
    let at = |rest: &str| format!("{PREFIX}/comics/{rest}");
    Router::new()
        .route(&at(""), get(read::list).post(write::create))
        .route(&at("{comic_id}/"), get(read::one).patch(write::update).delete(write::remove))
        .route(&at("{comic_id}/publish/"), post(lifecycle::publish))
        .route(&at("{comic_id}/archive/"), post(lifecycle::archive))
        .route(&at("{comic_id}/unarchive/"), post(lifecycle::unarchive))
}

/// A write's body (DRF's JSON, form and multipart parsers), a non-object
/// refused as a serializer refuses it (`general_message=serializer.errors`).
///
/// # Errors
/// 400 for an unreadable or non-object body; 415 for another type.
pub async fn body(req: Request) -> ApiResult<Body> {
    let (body, _) = read_files(req, &[]).await?;
    match body.shape_errors() {
        Some(e) => Err(e.into_general_error()),
        None => Ok(body),
    }
}

/// The project's strict serializers: every key outside `allowed` refused
/// with "Unknown field." before any field is read.
///
/// # Errors
/// 400 with the unknown keys as the general message.
pub fn strict(body: &Body, allowed: &[&str]) -> ApiResult<()> {
    body.unknown_fields(allowed).map_or(Ok(()), |e| Err(e.into_general_error()))
}

/// 400 "Comic not found.".
pub fn not_found() -> ApiError {
    ApiError::bad(NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strict_names_only_unknown_keys() {
        let body = Body::from_json(json!({"title": "x", "slug": "y"}).as_object().unwrap().clone());
        assert!(strict(&body, &["title", "slug"]).is_ok());
        let Err(ApiError::BadRequest { message, .. }) = strict(&body, &["title"]) else { panic!("refused") };
        assert_eq!(message.general, [json!({"slug": ["Unknown field."]})]);
    }

    #[test]
    fn not_found_is_a_400() {
        let ApiError::BadRequest { message, .. } = not_found() else { panic!("400") };
        assert_eq!(message.general, [json!(NOT_FOUND)]);
    }
}
