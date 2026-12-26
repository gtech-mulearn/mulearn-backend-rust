//! OpenAPI building blocks every crate's API description shares
//! (`docs/engineering/openapi.md`).
//!
//! The wire contract wraps every JSON answer in one envelope
//! (`{hasError, statusCode, message, response}`), so a route documents only
//! its `response` type and uses [`Envelope`] around it, with [`Page`] for
//! paged lists. Refusals that every route shares are reusable responses:
//! [`BadRequest`], [`Forbidden`] (a rejected token or a missing permission),
//! [`TooManyRequests`] and [`ServerError`]. [`base`] is the document the
//! server merges each crate's description into.
//!
//! These types describe the envelope that [`crate::envelope`] writes; they are
//! not used to write it. The API tests check real answers against the
//! schemas, so the two cannot drift apart unnoticed.

use serde::Serialize;
use serde_json::Value;
use utoipa::openapi::OpenApi;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{IntoParams, Modify, OpenApi as DeriveOpenApi, ToResponse, ToSchema};

pub use crate::pagination::Pagination;

#[path = "openapi_check.rs"]
pub mod check;

/// The name of the bearer-token security scheme routes refer to:
/// `security(("bearer" = []))`.
pub const BEARER: &str = "bearer";

/// The envelope's `message`: `general` texts, and on some refusals DRF's
/// field errors beside it (`{"general": [], "karma": ["…"]}`).
#[derive(Debug, Serialize, ToSchema)]
pub struct Message {
    /// Texts for the user, usually one. A refusal may carry a DRF error
    /// object here instead of a text.
    pub general: Vec<Value>,
}

/// The envelope around every JSON answer, with `T` as its `response`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Envelope<T> {
    /// `false` on success, `true` on a refusal.
    pub has_error: bool,
    /// The HTTP status, repeated (1000 on a rejected token).
    pub status_code: u16,
    /// Texts for the user.
    pub message: Message,
    /// The answer itself.
    pub response: T,
}

/// An empty `response`: `{}`.
#[derive(Debug, Serialize, ToSchema)]
pub struct Empty {}

/// A paged list's `response`: one page of rows and where it sits.
#[derive(Debug, Serialize, ToSchema)]
pub struct Page<T> {
    /// The rows of this page.
    pub data: Vec<T>,
    /// The page's position in the whole list.
    pub pagination: Pagination,
}

/// A refusal's body: `hasError` true, the status repeated, the reason in
/// `message`, and `response` (often `{}`; DRF field errors on some routes).
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    /// Always `true`.
    pub has_error: bool,
    /// The HTTP status, repeated.
    pub status_code: u16,
    /// The reason, for the user.
    pub message: Message,
    /// Extra detail; `{}` when there is none.
    pub response: Value,
}

/// A rejected or missing access token: 403 with `statusCode` 1000, which
/// tells clients to refresh the token. It has no `response` key (and no
/// other key, so it cannot be mistaken for a [`Refusal`]).
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TokenRejected {
    /// Always `true`.
    pub has_error: bool,
    /// `Invalid token header`, `Empty Token` or `Token Expired or Invalid`.
    pub message: Message,
    /// Always 1000.
    pub status_code: u16,
}

/// Either kind of 403.
#[derive(Debug, Serialize, ToSchema)]
#[serde(untagged)]
pub enum Refused {
    /// The token was missing, malformed, expired or for a suspended account.
    Token(TokenRejected),
    /// A valid caller without the permission the route needs.
    Permission(Refusal),
}

/// A server error's `response`.
#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorId {
    /// 32 hex characters, also written to the log with the cause.
    pub error_id: String,
}

/// A file's bytes, in a download or a multipart upload; the media type is
/// the response's or the part's.
#[derive(ToSchema)]
#[schema(content_media_type = "application/octet-stream")]
pub struct FileBytes(#[allow(dead_code)] String);

/// The request was refused: the reason is in `message`.
#[derive(ToResponse)]
pub struct BadRequest(#[allow(dead_code)] Refusal);

/// The token was rejected (`statusCode` 1000), or the caller lacks the
/// permission the route needs (`statusCode` 403).
#[derive(ToResponse)]
pub struct Forbidden(#[allow(dead_code)] Refused);

/// Too many requests from this client: wait for the `Retry-After` seconds.
#[derive(ToResponse)]
pub struct TooManyRequests(#[allow(dead_code)] Refusal);

/// Something failed on the server. The `error_id` is logged with the cause.
#[derive(ToResponse)]
pub struct ServerError(#[allow(dead_code)] Envelope<ErrorId>);

/// The paging query of a paged list (`docs/architecture/wire-contract.md`).
#[derive(Debug, IntoParams)]
#[into_params(parameter_in = Query)]
#[allow(non_snake_case, dead_code)] // the parameters' wire names; read by `pagination::PageQuery`
pub struct PageParams {
    /// Page number from 1. Past the last page answers the last page.
    pageIndex: Option<u32>,
    /// Rows per page, 1 to 1,000 (default 10).
    perPage: Option<u32>,
    /// Text to search for; the route's description says in which fields.
    search: Option<String>,
    /// A sort key, `-` in front for descending; the route's description lists the keys.
    sortBy: Option<String>,
}

/// Adds the bearer scheme, so routes can say `security(("bearer" = []))`.
struct BearerScheme;

impl Modify for BearerScheme {
    fn modify(&self, doc: &mut OpenApi) {
        let scheme = HttpBuilder::new().scheme(HttpAuthScheme::Bearer).bearer_format("JWT").build();
        doc.components.get_or_insert_with(Default::default).add_security_scheme(BEARER, SecurityScheme::Http(scheme));
    }
}

/// The shared parts: info, the bearer scheme, and the envelope schemas and
/// responses above.
#[derive(DeriveOpenApi)]
#[openapi(
    info(
        title = "μLearn API",
        description = "The μLearn backend API as served by mulearn-rs. Every JSON answer is the envelope \
            `{hasError, statusCode, message, response}`; each operation documents its `response`. \
            Routes that need a login take `Authorization: Bearer <access token>`; a rejected token is \
            403 with `statusCode` 1000, the signal to refresh it.",
        license(name = "MIT")
    ),
    components(
        schemas(Message, Empty, Pagination, Refusal, TokenRejected, Refused, ErrorId, Envelope<ErrorId>, FileBytes),
        responses(BadRequest, Forbidden, TooManyRequests, ServerError)
    ),
    modifiers(&BearerScheme)
)]
struct Base;

/// The base document, versioned with the workspace, that crate
/// descriptions are merged into.
///
/// ```
/// let doc = platform::openapi::base();
/// let json = serde_json::to_value(&doc).unwrap();
/// assert_eq!(json["openapi"], "3.1.0");
/// assert_eq!(json["components"]["securitySchemes"]["bearer"]["scheme"], "bearer");
/// assert!(json["components"]["responses"]["Forbidden"].is_object());
/// ```
#[must_use]
pub fn base() -> OpenApi {
    let mut doc = Base::openapi();
    env!("CARGO_PKG_VERSION").clone_into(&mut doc.info.version);
    doc
}

#[cfg(test)]
#[path = "openapi_tests.rs"]
mod tests;
