//! Media routes (Django `api/media/views.py`) and the media file route
//! (`utils/media_serving.py` `serve_media`).
//!
//! | Route | Method | Access | Module |
//! |---|---|---|---|
//! | `media/uploads/` | POST | login, then the purpose's upload rule | [`uploads`] |
//! | `media/internal/uploads/{upload_id}/complete/` | POST | `X-Media-Service-Key` | [`internal`] |
//! | `media/internal/{media_id}/resolve/` | GET | `X-Media-Service-Key` | [`internal`] |
//! | `/muback-media/{*path}` | GET | public | [`file`] |
//!
//! The three `media/` routes exist only when the five `MEDIA_*` settings
//! are set ([`platform::config::MediaSettings`]); otherwise they answer the
//! API's JSON `404` and the server logs one warning at startup.
//!
//! Changes from Django:
//! - W5-MDA-1: the file route serves only regular files inside the media
//!   root; anything else is the API's JSON `404` (Django's was an HTML page).
//! - W5-MDA-2: a body that is not a JSON object reads as an empty one.
//! - W5-MDA-3: an expired `PENDING` upload can no longer be completed.
//! - W5-MDA-4: a size beyond the column is refused like any bad size.
//! - W5-MDA-5: at most 20 unexpired `PENDING` or `READY` uploads per user,
//!   counted under the user's row lock.

pub mod internal;
pub mod uploads;

use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::http::header::IF_MODIFIED_SINCE;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use platform::envelope::ApiError;

use crate::SiteState;

/// `GET /muback-media/{*path}`: a file under the media root.
pub async fn file(
    State(st): State<SiteState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Response {
    let Ok(Path(path)) = path else { return ApiError::NotFound.into_response() };
    let since = headers.get(IF_MODIFIED_SINCE).and_then(|v| v.to_str().ok());
    st.core.media.serve(&path, since).await
}

/// The media routes; the `media/` ones only when the worker is set.
pub fn routes(worker_on: bool) -> Router<SiteState> {
    const M: &str = "/api/v1/media";
    let files = Router::new().route("/muback-media/{*path}", get(file));
    if !worker_on {
        tracing::warn!("MEDIA_* settings not set: media uploads are off and profile covers stay on disk");
        return files;
    }
    files
        .route(&format!("{M}/uploads/"), post(uploads::create))
        .route(&format!("{M}/internal/uploads/{{upload_id}}/complete/"), post(internal::complete))
        .route(&format!("{M}/internal/{{media_id}}/resolve/"), get(internal::resolve))
}
