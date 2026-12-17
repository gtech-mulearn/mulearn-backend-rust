# The wire contract

The dashboard, the mobile app and the Discord bot must not notice which backend answered. Every migrated route keeps what they read. This page lists it. [ADR 0002](../adr/0002-keep-the-wire-contract.md) records the decision.

## The envelope

Every JSON response has this shape, with keys in this order:

```json
{"hasError": false, "statusCode": 200, "message": {"general": []}, "response": {}}
```

| Case | HTTP | Body |
|---|---|---|
| Success | 200 | `hasError: false`, `statusCode: 200`. `message.general` may carry a success text, e.g. `"Interest Group edited successfully"`. |
| Validation failure, general | 400 | `hasError: true`, `statusCode: 400`, `message.general: ["<text>"]`, `response: {}`. |
| Validation failure, per field (DRF) | 400 | DRF's field errors `{"<field>": ["<text>", …]}`, in DRF's order and wording. Each route keeps where Django put them: in `response` (`CustomResponse(response=serializer.errors)`, with an empty `message.general`) or merged into `message` beside `general` (`CustomResponse(message=serializer.errors)`). |
| Token rejected | 403 | `{"hasError": true, "message": {"general": ["<text>"]}, "statusCode": 1000}`, with no `response` key. `statusCode: 1000` tells the clients to refresh the access token. |
| Unknown path | 404 | The envelope with `statusCode: 404` and `message.general: ["Not found"]`. Django sent an HTML page, but behind nginx only migrated paths reach Rust (accepted difference D2). |
| Forbidden | 403 | The envelope with `statusCode: 403`, for a logged-in caller who may not do this. |
| Server error | 500 | `message.general: ["Something went wrong. Please try again."]`, `response: {"error_id": "<32 hex>"}`. The same `error_id` is logged with the error, the request id and the route. |
| Unsupported body type | 415 | The envelope with `statusCode: 415`, as DRF answers a content type it has no parser for. |
| Deadline passed | 504 | An empty body. The request ran longer than `MULEARN_RS_REQUEST_TIMEOUT_SECS`; nginx times out first in practice. |

### Token messages

| Situation | `message.general` |
|---|---|
| No `Authorization` header, or not `Bearer <token>` | `Invalid token header` |
| `Bearer` with no token | `Empty Token` |
| Bad signature, malformed token, expired, wrong token family (refresh or Launchpad token), unknown or suspended account | `Token Expired or Invalid` |

## Pagination

Routes that page take `pageIndex`, `perPage` and `search` query parameters and answer `{"data": [...], "pagination": {...}}`:

```json
{"count": 36119, "totalPages": 1806, "isNext": true, "isPrev": false, "nextPage": 2}
```

- `perPage` is clamped to 1–1000; the default is 10.
- A page past the end returns the last page, as in Django.
- `pageIndex` below 1 returns the first page. Django returned the last rows (B20, fixed).
- Rank on a searched board is the row's position on the whole board, not in the search result.

See [modules/platform/pagination-and-search.md](../modules/platform/pagination-and-search.md).

## Request bodies

Write routes accept `application/json` and `application/x-www-form-urlencoded`, as DRF does. Other content types get 415. A body that is not valid JSON gets 400 `JSON parse error - …`. The text after the dash is the Rust parser's wording, not Python's (accepted difference D1).

## Field names and formats

- Field names are copied from the Django serializers, including their inconsistencies (`total_karma` and `karma`, `campus_name` and `ig_name`). Renaming them would break clients.
- Datetimes use the two formats Django sends: DRF's `2026-12-17T10:20:30.123456Z` and Python's `str(datetime)`, `2026-12-17 10:20:30+00:00`. Each field keeps the format it had.
- Picture URLs are `{BE_DOMAIN_NAME}/muback-media/user/{profile|cover}/<user_id>.png`, or `null` when there is no file. Covers will move to the R2 media worker ([ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md)); the field stays a URL.
- Lists Django returned in no defined order (B21) are sorted deterministically. Clients never relied on the order.

## Accepted differences

These are the only places a client could tell the two backends apart. Each was checked and judged harmless:

| # | Difference | Why it is accepted |
|---|---|---|
| D1 | The detail after `JSON parse error - ` | Clients do not parse it. |
| D2 | JSON 404 instead of Django's HTML page for an unknown path | nginx sends only migrated paths to Rust. |

Every other difference is a fixed latent bug, listed in the wave's [slice document](../slices/).
