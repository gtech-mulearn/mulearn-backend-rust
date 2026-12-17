# 0019. Answer CORS and send the security headers exactly as Django does

- Status: Accepted
- Date: 2026-12-17
- Deciders: migration lead

## Context

The dashboard calls the API from another origin (for example `app.mulearn.org` to the API host, and `mulearn-dashboard.vercel.app` to dev). The browser therefore sends a preflight `OPTIONS` before every call with an `Authorization` header or a JSON body, and refuses any answer without `access-control-allow-origin`.

Until this decision Rust sent no CORS headers and had no preflight handling. Moving any dashboard route to Rust would have broken it in browsers, although every test and the parity run passed: neither sent an `Origin`. The mobile app does not use CORS, so only the web dashboard would have failed.

Measured on Django dev on 2026-12-17 (`django-cors-headers`, `CORS_ALLOW_ALL_ORIGINS = True`, no credentials, plus `SecurityMiddleware` and `XFrameOptionsMiddleware`):

| Request | Django's answer |
|---|---|
| `OPTIONS` with `Access-Control-Request-Method`, any path | 200, empty body, `access-control-allow-origin: *`, `access-control-allow-headers: accept, authorization, content-type, user-agent, x-csrftoken, x-requested-with`, `access-control-allow-methods: DELETE, GET, OPTIONS, PATCH, POST, PUT`, `access-control-max-age: 86400` |
| Any request with `Origin` | `access-control-allow-origin: *` on every answer, errors included |
| Any request except a preflight | `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin`, `Cross-Origin-Opener-Policy: same-origin` |

Rust sent none of the four security headers either.

## Decision

`platform::browser::middleware` reproduces the table above on every Rust route, including the fallback 404, refused tokens, timeouts and panics:

- a preflight is answered before routing, so it needs no login;
- the CORS headers are added only when the request has an `Origin`, as Django does;
- the security headers are added to every answer except preflights, which carry none in Django either (the first parity run with header checks caught Rust adding them there).

Rust adds one header for browsers: `access-control-expose-headers: x-request-id` ([ADR 0018](0018-request-id-on-every-request.md)).

`*` stays. Tokens travel in the `Authorization` header, never in cookies, and credentials are not allowed. A page on another site can call the API only with a token it already holds, so allowing every origin exposes nothing.

The parity harness now sends an `Origin` on every request and compares `access-control-allow-origin`, the preflight headers and the four security headers. It runs preflights on a login route, a public board and a path Rust does not serve. No rule may explain a header difference: any difference is a REGRESSION.

## Consequences

- Dashboard routes can move to Rust without breaking browsers.
- nginx must not add CORS headers for Rust routes, or browsers will see two `access-control-allow-origin` values and refuse the answer. Django and Rust each send their own.
- A plain `OPTIONS` (without `Access-Control-Request-Method`) still gets Rust's 405 where Django's DRF returns a metadata document. Browsers never send one, and no client in the dashboard or the app does.
- Tests: `browsers_get_djangos_cors_and_security_headers` covers a board with and without `Origin`, a refused token, an unknown path, and preflights on three paths. With the layer removed it fails.

## Alternatives considered

- **Restrict origins to the known dashboard hosts.** It would be stricter than Django and would break preview deployments and local development without adding protection, since no credentials are involved. It can be revisited when cookies or credentials are introduced.
- **`tower_http::cors::CorsLayer`.** It answers `*` even without an `Origin` and formats lists differently. A small middleware matches Django exactly.
- **Let nginx add CORS.** Django already sends its own, so nginx would have to treat Django and Rust routes differently and keep that list in step with the cutover. One rule per backend is simpler.
