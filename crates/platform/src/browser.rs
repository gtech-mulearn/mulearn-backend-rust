//! What browsers see: CORS and the security headers, as Django sends them.
//!
//! The dashboard calls the API from another origin, so a route moved to Rust
//! must answer CORS exactly as Django does, or the browser blocks it. Django
//! uses `django-cors-headers` with `CORS_ALLOW_ALL_ORIGINS = True` and no
//! credentials (tokens travel in the `Authorization` header, never in
//! cookies, so `*` exposes nothing a page could not fetch itself). Measured on
//! dev, 2026-12-17:
//!
//! * a preflight (`OPTIONS` with `Access-Control-Request-Method`) on any path
//!   gets 200 with an empty body, without reaching a view;
//! * every response to a request with an `Origin` gets
//!   `access-control-allow-origin: *`, errors included;
//! * every other response carries `X-Frame-Options: DENY`,
//!   `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin` and
//!   `Cross-Origin-Opener-Policy: same-origin` (a preflight answer has none:
//!   it has no body for them to protect).
//!
//! Rust adds one header: `access-control-expose-headers: x-request-id`, so
//! the dashboard can show the id of a failed request.

use axum::body::Body;
use axum::extract::Request;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_EXPOSE_HEADERS, ACCESS_CONTROL_MAX_AGE, ACCESS_CONTROL_REQUEST_METHOD, ORIGIN, REFERRER_POLICY,
    VARY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

/// `django-cors-headers`' default allowed request headers.
pub const ALLOW_HEADERS: &str = "accept, authorization, content-type, user-agent, x-csrftoken, x-requested-with";
/// `django-cors-headers`' default allowed methods.
pub const ALLOW_METHODS: &str = "DELETE, GET, OPTIONS, PATCH, POST, PUT";
/// Preflight cache time, as Django (one day).
pub const MAX_AGE: &str = "86400";

const COOP: HeaderName = HeaderName::from_static("cross-origin-opener-policy");

/// Answers preflights and adds the CORS and security headers.
pub async fn middleware(req: Request, next: Next) -> Response {
    let has_origin = req.headers().contains_key(ORIGIN);
    let preflight = req.method() == Method::OPTIONS && req.headers().contains_key(ACCESS_CONTROL_REQUEST_METHOD);
    let mut res = if preflight {
        let mut res = Response::new(Body::empty());
        *res.status_mut() = StatusCode::OK;
        res
    } else {
        next.run(req).await
    };
    let h = res.headers_mut();
    h.append(VARY, HeaderValue::from_static("origin"));
    if has_origin {
        h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        h.insert(ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("x-request-id"));
        if preflight {
            h.insert(ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static(ALLOW_HEADERS));
            h.insert(ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static(ALLOW_METHODS));
            h.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static(MAX_AGE));
        }
    }
    if !preflight {
        for (name, value) in [
            (X_FRAME_OPTIONS, "DENY"),
            (X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (REFERRER_POLICY, "same-origin"),
            (COOP, "same-origin"),
        ] {
            h.entry(name).or_insert(HeaderValue::from_static(value));
        }
    }
    res
}
