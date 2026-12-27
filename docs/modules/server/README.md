# Server: the `mulearn-api` binary (`crates/server`)

The server crate owns no routes of its own. It joins the module routers into one application, wraps them in the standard layers, adds the operational routes, and runs the process.

## Files

| File | What it does |
|---|---|
| `src/lib.rs` | `api(core)`: merges the module routers (leaderboard, profile, site, events, calendar, identity, catalog), sets the JSON 404 fallback and applies `with_layers`. `serve(...)`: adds `/healthz`, `/readyz` and `/metrics`, listens, shuts down gracefully and closes the pool within `CLOSE_DEADLINE` (`close_pool`). |
| `src/main.rs` | Process setup only: tracing, the Prometheus recorder, `Settings::from_env`, bind, connect the pool, build `Core`, serve until SIGINT or SIGTERM. |
| `tests/api/*.rs` | Integration tests that drive the real router (see below). |
| `examples/microbench.rs` | Function-level benchmark cases for the [performance report](../../performance/README.md). |

The integration tests call `api()` directly, so tests and production serve the same router.

## Startup order

1. `telemetry::init_tracing()`: compact logs, or JSON when `MULEARN_RS_LOG_FORMAT=json`; the filter comes from `RUST_LOG` (default `info`).
2. `telemetry::init_metrics()`: the Prometheus recorder.
3. `Settings::from_env()`. It fails fast on a missing or invalid setting ([configuration.md](../../architecture/configuration.md)).
4. Bind the listener. A port already in use fails here, before any database work.
5. `db::connect`: the MySQL pool. Every new connection sets the session `max_execution_time` and READ COMMITTED isolation ([database-and-state.md](../platform/database-and-state.md)).
6. `Core::new`: the token verifier, the media store, the HTTP client, the webhook sender and the optional Django cache connection.
7. `LeaderboardState::new` starts the 60 s snapshot refresher. `/readyz` answers `ready` when MySQL answers, and 503 otherwise. `/healthz` only says the process is up.

## Request path

```
nginx ─► TimeoutLayer (504 after MULEARN_RS_REQUEST_TIMEOUT)
          └► CatchPanicLayer (500 + error_id, mulearn_panics_total)
             └► TraceLayer (span: method, path, x-request-id)
                └► Propagate / Set x-request-id
                   └► SetSensitiveRequestHeaders (Authorization hidden in logs)
                      └► record_metrics (mulearn_http_requests_total, mulearn_http_request_seconds)
                         └► module router ─► handler (AuthUser extractor if the route needs a login)
                         └► fallback: 404 {"message":{"general":["Not found"]}}
```

The layers are built in `platform::http::with_layers` ([http-and-telemetry.md](../platform/http-and-telemetry.md)).

## Shutdown

On SIGINT or SIGTERM, the server stops accepting connections and lets in-flight requests finish. It then closes the database pool, waiting at most `CLOSE_DEADLINE` (10 s) for the pool to get its connections back (`close_pool`); if some are still out, it logs a warning with the pool's size and idle count and exits anyway. sqlx's own `close` has no limit, and in the load test of 2026-12-27 one connection that never came back kept the stopped server running. The leaderboard refresh task ends once the pool is closed. The webhook queue is in memory and is not drained, so messages still queued at exit are lost ([webhooks.md](../platform/webhooks.md)). A transactional outbox is the planned fix.

## Roles

None. Access rules live in the modules. See [roles/permission-matrix.md](../../roles/permission-matrix.md).

## Tests

`crates/server/tests/api/` runs against a throwaway local database (`mu_test`, built with `scripts/local_db.sh`) and local fakes for the authserver and the Discord webhook. Tokens are signed with a test key, never with the real `SECRET_KEY`.

| File | Tests | Covers |
|---|---|---|
| `common/` | harness | `mod.rs`: the router on `mu_test`, requests (`spawn_json` sends one on its own task), `settled` and `at_once`; `upstream.rs`: the fake authserver and Discord webhook; `fixtures.rs`: token minting, fixture lookups (an Admin, someone else); `roles.rs`: role links granted and taken back |
| `identity.rs` | 3 | Login proxies |
| `leaderboard.rs` | 5 | Boards, paging, search, mentor boards; the retired Wadhwani paths answer 404 |
| `profile_read.rs` | 4 | Own and public profiles, logs, levels, badges, feed |
| `profile_write/` | 10 | `account.rs`: PATCH, change-password, share toggle; `interest_groups.rs`: ig-edit; `socials_and_covers.rs`: socials, cover |
| `concurrency.rs` | 4 | Simultaneous identical writes per route, no deadlock, no duplicate rows ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)); READ COMMITTED on every connection |
| `permissions.rs` | 3 | `platform::permission` against the database and Django's Redis cache |
| `extractors.rs` | 2 | The optional-login extractors against the account state |
| `site_reads.rs`, `site_boards.rs`, `site_igs.rs`, `site_campus.rs`, `site_jobs.rs`, `site_careers.rs`, `site_external.rs`, `site_coupon.rs` | 6, 3, 5, 2, 1, 1, 2, 2 | The public site pages, each against SQL written apart from the route's ([site](../site/README.md)) |
| `events_public.rs` | 5 | Public event list, featured list and detail ([events](../events/README.md)) |
| `calendar_events.rs`, `calendar_sessions.rs`, `calendar_dashboard.rs` | 4, 6, 6 | Public event and session calendars and the dashboard calendar ([calendar](../calendar/README.md)) |
| `catalog_lists.rs`, `catalog_colleges.rs`, `catalog_college_change/` | 3, 4, 8 | Location dropdowns and filter lists, the college list, change-college ([catalog](../catalog/README.md)) |
| `catalog_locations/` | 10 | The admin location pages: `reads.rs` (access, lists, the schema's location columns, 405), `writes.rs` (every level, DRF's errors, deletes refused while in use), `races.rs` (lock waits seen in MySQL) |
| `catalog_partners/` | 8 | Community partners: `reads.rs` (sorts, search, the group filter, paging, one partner), `writes.rs` (access, links kept and moved, Django's IG-list version, DRF's errors), `scope.rs` (per-IG leads, ADR 0032), `races.rs` (link edits at once) |
| `ops.rs` | 5 | Serving on a real socket until shutdown; `/healthz`, `/readyz`, `/metrics`; the JSON 404 fallback and request ids; CORS and security headers |

112 tests in all.

To run them, see [operations/running-tests.md](../../operations/running-tests.md).
