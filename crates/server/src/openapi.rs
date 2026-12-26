//! The API description (`docs/engineering/openapi.md`):
//! [`platform::openapi::base`] with each documented crate's operations
//! nested under its route prefix. [`PATH`] serves it when
//! `MULEARN_RS_OPENAPI` is on; `docs/api/openapi.json` keeps a copy that a
//! test holds to the code.

use axum::Router;
use axum::body::Bytes;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use platform::envelope::ApiError;
use utoipa::OpenApi as _;
use utoipa::openapi::OpenApi;

/// Where the description is served.
pub const PATH: &str = "/api/v1/openapi.json";

/// Every documented crate: its route prefix and its operations. A crate
/// joins the description with one line here.
#[must_use]
pub fn parts() -> Vec<(&'static str, OpenApi)> {
    vec![(vouchers::PREFIX, vouchers::openapi::ApiDoc::openapi())]
}

/// The whole description: the base with every part nested in.
#[must_use]
pub fn document() -> OpenApi {
    parts().into_iter().fold(platform::openapi::base(), |doc, (prefix, part)| doc.nest(prefix, part))
}

/// The description as indented JSON with a final newline: what [`PATH`]
/// serves and what `docs/api/openapi.json` holds.
///
/// # Errors
/// Serialization fails (these types always serialize).
pub fn json() -> serde_json::Result<String> {
    document().to_pretty_json().map(|text| text + "\n")
}

/// The route serving [`json`], rendered once when the router is built.
pub fn router() -> Router {
    let rendered = json().map(Bytes::from).map_err(|e| e.to_string());
    Router::new().route(PATH, get(move || std::future::ready(answer(rendered.clone()))))
}

/// The rendered description, or a 500 if it could not be rendered.
fn answer(rendered: Result<Bytes, String>) -> Response {
    match rendered {
        Ok(body) => ([(CONTENT_TYPE, "application/json")], body).into_response(),
        Err(e) => ApiError::internal(anyhow::anyhow!(e)).into_response(),
    }
}

#[cfg(test)]
#[path = "openapi_tests.rs"]
mod tests;
