# HTTP layers, logs, metrics and time (`http.rs`, `request_id.rs`, `browser.rs`, `telemetry.rs`, `time.rs`)

## Layers on every request

`with_layers(router, timeout)` wraps the application router. From the outside in:

1. `Authorization` is marked sensitive, so it is never logged.
2. **Request id** (`request_id.rs`, [ADR 0018](../../adr/0018-request-id-on-every-request.md)). An incoming `x-request-id` is kept only if it has 1 to 64 characters from `A-Z a-z 0-9 - _ . :`; otherwise a UUID v4 replaces it. The id is put in the request headers, in the extensions as `RequestId` (an extractor for handlers that call other services) and on the response.
3. **Span and access log.** A tracing span opens with `method`, `path`, `request_id` and an empty `user_id`. `AuthUser` fills `user_id` after a token is accepted. Every log line inside the span carries these fields, and one `info` line per response gives the status and the latency in ms.
4. **Browser headers** (`browser.rs`, [ADR 0019](../../adr/0019-cors-and-security-headers-as-django.md)). Preflights (`OPTIONS` with `Access-Control-Request-Method`) get 200 at once, with Django's allowed headers, methods and a one-day max age. A request with an `Origin` gets `access-control-allow-origin: *` and `access-control-expose-headers: x-request-id`. Every answer except a preflight gets `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin` and `Cross-Origin-Opener-Policy: same-origin`. Panics, timeouts and 404s pass through this layer too.
5. A panic in a handler becomes the 500 envelope and counts `mulearn_panics_total`. The process keeps serving.
6. The request deadline (`MULEARN_RS_REQUEST_TIMEOUT_SECS`, 30 s): past it, 504.
7. Metrics per matched route: `mulearn_http_requests_total{route,method,status}` and the `mulearn_http_request_seconds` histogram. Unmatched paths are labelled `unmatched`, so scanners cannot create unbounded label values.

## Client address and rate limits

`server::api` adds `client_ip::middleware` around every route. It puts `ClientIp` in the request's extensions: the N-th `X-Forwarded-For` entry from the right, N being `MULEARN_RS_TRUSTED_PROXIES` (default 1, nginx), or the socket peer when the header has fewer entries or an entry is not an address. `serve` runs with connect info, so the peer is known. This is the authserver's `client_ip` rule. Django's limits used the first entry or the whole header, which the client writes, so the limits could be dodged (W1-B31).

`throttle::Limiter::new(scope, Rate::per_minute(n))` allows `n` requests per minute per key as a burst of `n` that refills evenly (one instant per key, swept when idle). A refused request gets DRF's 429 envelope with `Retry-After` and counts `mulearn_throttled_total{scope}`. Counters are per process. `take(key)` counts the same way but returns the wait in seconds, for a route that answers with its own text (`ApiError::Limited`).

```rust
st.limits.campus_details.check(&ip.to_string())?;   // handler takes `ClientIp(ip): ClientIp`
```

## Operational routes

`/healthz` (liveness), `/readyz` (MySQL answers within 2 s) and `/metrics` (Prometheus text). They get a request id too, but no CORS or access log. They are for the load balancer and Prometheus and must not be reachable from the internet. See [architecture/configuration.md](../../architecture/configuration.md#operational-endpoints).

## Logs

`init_tracing()` writes to stdout:
- JSON when `MULEARN_RS_LOG_FORMAT=json` (production), human-readable text otherwise;
- filtered by `RUST_LOG`, default `info`. The per-request access line is the `tower_http::trace::on_response` target: `RUST_LOG=info,tower_http=warn` drops it. The benchmark scripts run at `warn`.

Calls to other services carry the id: the login proxies send `x-request-id` to the authserver, and each Discord message is delivered inside the span of the request that queued it, so a failed delivery is logged with that request's id.

Error tracking (Sentry or similar) is added after the last module moves ([ADR 0018](../../adr/0018-request-id-on-every-request.md)). It will tag events with the span's `request_id` and `user_id`.

## Shutdown

The server stops accepting connections on SIGTERM or Ctrl-C and finishes the requests in flight. The integration test `serve_answers_on_a_socket_until_shutdown` checks this on a real socket.

## Time

MySQL `DATETIME` columns hold naive UTC. Django sends two text formats, and each field keeps the one it had:

| Function | Format | Example |
|---|---|---|
| `drf_datetime` | DRF serializer | `2026-12-17T10:20:30.123456Z` |
| `py_str_datetime` | Python `str(datetime)` | `2026-12-17 10:20:30+00:00` |
| `py_isoformat` | Python `isoformat()` of a naive datetime (raw SQL rows) | `2026-12-17T10:20:30` |
| `strptime_ymd` | parses as Python `strptime(text, "%Y-%m-%d")` | `2026-1-5` → 2026-01-05 |
| `month_range(now)` | UTC half-open month | `[2026-12-01 00:00, 2027-01-01 00:00)` |

**Fix (B8):** Django built naive month boundaries in local time, which logged a RuntimeWarning on every request. It was correct only because `TIME_ZONE = "UTC"`.
