# 0018. Every request carries a request id, end to end

- Status: Accepted (owner asked for it, 2026-12-17)
- Date: 2026-12-17
- Deciders: product owner, migration lead

## Context

The Django backend has no monitoring. A user who reports "it failed" gives us a time and a screen, and nothing links that to a log line. The owner asked that every request get a request id now, and that error tracking (Sentry or similar) be added once every module is migrated.

Before this decision Rust already set `x-request-id`, but with gaps:
- it kept any id a client sent, of any length and content, and wrote it to logs;
- `/healthz`, `/readyz` and `/metrics` had none;
- calls to the authserver did not carry it;
- at the default `info` level nothing was logged for a successful request, so the id appeared in no log line;
- Discord deliveries ran outside the request and logged failures without it.

## Decision

1. **One id per request.** `platform::request_id::middleware` runs first. It keeps an incoming `x-request-id` only if it has 1 to 64 characters from `A-Z a-z 0-9 - _ . :`, and otherwise makes a UUID v4. The id goes into the request headers, the request extensions (`RequestId`, an extractor) and the response headers, on every route: API, fallback 404, preflights and the ops routes.
2. **nginx starts it.** In production nginx sets `proxy_set_header X-Request-Id $request_id;` for both upstreams (Django and Rust) and writes `$request_id` in its access log. nginx overwrites whatever the client sent, so the id cannot be chosen by a client. The validation in step 1 covers anything that reaches Rust another way.
3. **Every log line has it.** The tracing span `http` carries `method`, `route` (the matched route template, or `unmatched`), `request_id` and, after login, `user_id`. One access-log line per request is written at `info` (`tower_http::trace::on_response`, with status and latency in ms). JSON logs (`MULEARN_RS_LOG_FORMAT=json`) carry the span fields on every event.
4. **It travels.** Calls to the authserver send `x-request-id`. A Discord message is delivered inside the span of the request that queued it, so a delivery failure is logged with that id.
5. **Browsers can read it.** CORS responses expose `x-request-id` ([ADR 0019](0019-cors-and-security-headers-as-django.md)), so the dashboard can show it in an error toast.

Sentry (or another error tracker) comes after the last module is migrated. It will read the same span: the request id and user id become the event's tags.

## Consequences

- A support report with a request id finds the nginx line, the Rust lines and the authserver's lines.
- The access log costs one line per request. The benchmark scripts run at `RUST_LOG=warn`; production can drop the line with `RUST_LOG=info,tower_http=warn`.
- Django does not log the id. Until a route moves to Rust, nginx's access log is the only place its id appears.
- Tests: `request_ids_are_kept_only_when_safe`, the ops test (ids on `/healthz`, `/readyz`, `/metrics`) and the login proxy test (the id reaches the authserver). A property test checks that a kept id is short, plain and a valid header value.

## Alternatives considered

- **Put the id in the JSON envelope.** It would change the wire contract on every route ([ADR 0002](0002-keep-the-wire-contract.md)). The header carries the same information.
- **Trust any incoming id.** A client could write arbitrary text into our logs and into other services' headers, or reuse another request's id to confuse an investigation.
- **Add Sentry now.** The owner chose to add it once, at the end, for all modules.
