# HTTP layers, logs, metrics and time (`http.rs`, `telemetry.rs`, `time.rs`)

## Layers on every request

`with_layers(router, timeout)` wraps the application router. From the outside in:

1. `Authorization` is marked sensitive, so it is never logged.
2. `x-request-id` is kept from nginx, or a UUID is generated. It is returned on the response.
3. A tracing span opens with the method, path and request id. Every log line inside it carries them.
4. A panic in a handler becomes the 500 envelope and counts `mulearn_panics_total`. The process keeps serving.
5. The request deadline (`MULEARN_RS_REQUEST_TIMEOUT_SECS`, 30 s): past it, 504.
6. Metrics per matched route: `mulearn_http_requests_total{route,method,status}` and the `mulearn_http_request_seconds` histogram. Unmatched paths are labelled `unmatched`, so scanners cannot create unbounded label values.

## Operational routes

`/healthz` (liveness), `/readyz` (MySQL answers within 2 s) and `/metrics` (Prometheus text). See [architecture/configuration.md](../../architecture/configuration.md#operational-endpoints).

## Logs

`init_tracing()` writes to stdout:
- JSON when `MULEARN_RS_LOG_FORMAT=json` (production), human-readable text otherwise;
- filtered by `RUST_LOG`, default `info`.

## Shutdown

The server stops accepting connections on SIGTERM or Ctrl-C and finishes the requests in flight. The integration test `serve_answers_on_a_socket_until_shutdown` checks this on a real socket.

## Time

MySQL `DATETIME` columns hold naive UTC. Django sends two text formats, and each field keeps the one it had:

| Function | Format | Example |
|---|---|---|
| `drf_datetime` | DRF serializer | `2026-12-17T10:20:30.123456Z` |
| `py_str_datetime` | Python `str(datetime)` | `2026-12-17 10:20:30+00:00` |
| `month_range(now)` | UTC half-open month | `[2026-12-01 00:00, 2027-01-01 00:00)` |

**Fix (B8):** Django built naive month boundaries in local time, which logged a RuntimeWarning on every request. It was correct only because `TIME_ZONE = "UTC"`.
