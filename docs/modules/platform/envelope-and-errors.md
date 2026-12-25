# Envelope and errors (`envelope.rs`)

Every handler returns `ApiResult<Response>`, which is `Result<Response, ApiError>`. Success paths build the μLearn envelope, and error paths are `ApiError` values. Both serialize to the exact JSON Django's `CustomResponse` produced, key order included (`serde_json` is built with `preserve_order`).

## Building success responses

| Function | Body |
|---|---|
| `ok(&value)` | `{"hasError": false, "statusCode": 200, "message": {"general": []}, "response": value}` |
| `ok_message(text)` | the same, with `message.general: [text]` and `response: {}` |
| `ok_with(&message, &value)` | a custom message and a response |
| `success_bytes(&value)` | the serialized bytes, for responses prepared ahead of time (the leaderboard's top-20 bodies) |

## Error kinds

| `ApiError` | HTTP | Body |
|---|---|---|
| `bad(text)` | 400 | `message.general: [text]`, `response: {}` |
| `bad_response(value)` | 400 | DRF field errors in `response` (`CustomResponse(response=serializer.errors)`) |
| `bad_fields(map)` | 400 | DRF field errors merged into `message` (`CustomResponse(message=serializer.errors)`) |
| `Forbidden(text)` | 403 | `statusCode: 403` |
| `Token(text)` | 403 | `{"hasError": true, "message": {"general": [text]}, "statusCode": 1000}`: the clients' refresh signal |
| `NotFound` | 404 | `message.general: ["Not found"]` |
| `NotFoundText(text)` | 404 | `message.general: [text]` and `statusCode: 404`: a view's `CustomResponse(general_message=…).get_failure_response(status_code=404, http_status_code=404)` |
| `Missing(text)` | 404 | `message.general: [text]` and `statusCode: 400`: a view's `get_failure_response(http_status_code=404)`, whose body code keeps its default |
| `coded(code, text)`, `Coded { code, message }` | 400 | `message.general: [text]` (plus any extra keys) and `statusCode: code`: a view's `get_failure_response(status_code=code)`, whose HTTP status keeps its default, 400 |
| `MethodNotAllowed(method)` | 405 | `message.general: ["Method \"PUT\" not allowed."]`, DRF's text. The router's `method_not_allowed_fallback` answers it for every served path, and axum adds the `Allow` header. It comes before any token check: DRF authenticates first, so on a view that needs a login Django answers a missing or bad token's 403 before the 405. No client sends these methods; parity classes the difference as INTENDED |
| `Unsupported(text)` | 415 | a body type DRF has no parser for |
| `Throttled(wait)` | 429 | `message.general: ["Request was throttled. Expected available in 7 seconds."]` ("1 second." for one) and a `Retry-After: 7` header, as DRF's `Throttled` |
| `Limited { text, wait }` | 429 | `message.general: [text]` and `Retry-After`, for a route with its own limit text |
| `internal(err)` | 500 | `message.general: ["Something went wrong. Please try again."]`, `response: {"error_id": …}` |

A 500 logs the error, an `error_id`, the request id and the route, and counts `mulearn_internal_errors_total`. Every `sqlx::Error` converts to a 500 with `?`. A panic becomes the same 500 through the HTTP layers.

## Changes from Django

- Django wrote `error_id` to a local `error.log` with no request id (P8). Rust logs it as JSON to stdout with the request id, so a 500 can be traced from nginx to the log line.
- Unknown paths get the JSON 404 instead of Django's HTML page (accepted difference D2).

## Tests

Key order and shapes are pinned by unit tests in `envelope.rs` and by every integration test that compares bodies.
