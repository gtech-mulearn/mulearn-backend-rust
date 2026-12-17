# Architecture overview

## The system around the Rust service

```
                     clients: dashboard (React), mobile app (Flutter), Discord bot
                                            │
                                            ▼
                                ┌────────────────────────┐
                                │ nginx                  │  map "$request_method $uri" → backend
                                └───────┬────────┬───────┘
                       migrated routes  │        │  everything else
                                        ▼        ▼
                       ┌────────────────────┐  ┌──────────────────────┐
                       │ mulearn-api (Rust) │  │ Django (gunicorn)    │
                       │ :8200              │  │ :8000                │
                       └──┬───────┬─────┬───┘  └───┬───────┬──────────┘
                          │       │     │          │       │
          one bounded pool│       │     │ outbound │       │ Celery jobs stay on Python
                          ▼       │     ▼          ▼       ▼
                  ┌─────────────┐ │  ┌───────────────┐  ┌───────┐
                  │ MySQL (one  │◀┼──│ authserver     │  │ Redis │◀── Rust bumps one Django
                  │ shared DB)  │ │  │ (login, tokens)│  │       │    cache key (IG list)
                  └─────────────┘ │  └───────────────┘  └───────┘
                                  ▼
                       Discord webhook (bot sync), media files
```

- **One database.** Rust reads and writes the same MySQL schema Django uses. There are no schema changes and no data migration. A route can move back to Django at any time without losing data. See [ADR 0007](../adr/0007-shared-database-no-schema-changes.md).
- **Same tokens.** The authserver signs access tokens with the shared `SECRET_KEY`. Rust checks them exactly as Django does, so a token is valid in Rust if and only if it is valid in Django. See [modules/platform/auth-and-tokens.md](../modules/platform/auth-and-tokens.md).
- **Same configuration.** Rust reads Django's environment variable names (`DATABASE_*`, `SECRET_KEY`, `AUTH_DOMAIN`, …), so one `.env` drives both. See [configuration.md](configuration.md).
- **Same responses.** Every route keeps Django's URL, JSON envelope, field names and messages. See [wire-contract.md](wire-contract.md).

## Crates

```
server (bin: mulearn-api)
 ├── identity     auth/*                       login proxies to the authserver
 ├── profile      dashboard/profile/*          21 operations
 │     └── leaderboard (reads the ranked snapshot for rank and percentile)
 ├── leaderboard  leaderboard/*                9 operations
 └── platform     envelope, token, auth, form, pagination, search, password,
                  media, webhook, db, config, http, telemetry, time
```

| Crate | Role | Docs |
|---|---|---|
| `platform` | Shared runtime: no routes of its own except `/healthz`, `/readyz`, `/metrics`. | [modules/platform/](../modules/platform/README.md) |
| `identity` | Four public login proxies. | [modules/identity/](../modules/identity/README.md) |
| `leaderboard` | Student, college, mentor and Wadhwani boards, plus the ranked snapshot. | [modules/leaderboard/](../modules/leaderboard/README.md) |
| `profile` | The profile area of the dashboard: own and public profiles, edits, logs, levels, socials, interest groups, cover pictures. | [modules/profile/](../modules/profile/README.md) |
| `server` | Wires the crates into one router and runs the process. | [modules/server/](../modules/server/README.md) |

Every future domain (company, mentor, campus, …) becomes one crate with the same shape:
- `lib.rs`: the router and the state;
- `repo.rs` or per-feature SQL: the queries;
- pure domain functions, unit-tested without a database;
- thin handlers that parse the request, call the domain and render the envelope.

## What happens to one request

1. nginx picks the backend from the method and path, and forwards with `X-Request-Id`.
2. The [HTTP layers](../modules/platform/http-and-telemetry.md) run, from the outside in:
   - the request id is kept, or one is generated;
   - a tracing span opens with the method, path and request id;
   - panics are caught and become the 500 envelope;
   - a deadline applies (`MULEARN_RS_REQUEST_TIMEOUT_SECS`, 30 s);
   - metrics are recorded per route.
3. axum matches the route. An unknown path gets the JSON 404 envelope.
4. The handler's arguments are extracted. If the handler takes `AuthUser`, the token is checked and the account must exist and not be suspended. A handler without `AuthUser` is public. There is no third mode. See [ADR 0005](../adr/0005-deny-by-default-auth-extractor.md).
5. The handler validates input with DRF's rules ([forms](../modules/platform/forms.md)), calls the domain code and runs SQL through the shared pool (UTC sessions, a per-statement deadline).
6. The response is the μLearn envelope. Errors are `ApiError` values with the same JSON Django sent.

## Background work inside the process

| Task | Interval | Purpose |
|---|---|---|
| Leaderboard refresher | 60 s (`MULEARN_RS_BOARD_REFRESH_SECS`) | Rebuilds the ranked snapshot. Readers swap to it atomically. |
| Discord webhook dispatcher | on demand | Delivers bot sync messages off the request path, with retries. |
| Caches (moka) | per cache | Account state 60 s, mentor boards 60 s, Wadhwani boards 15 min, karma feed 1 h per month, level catalogue 1 min. |

Celery jobs stay on Python until wave 5. The Django leaderboard cron is no longer needed for the routes Rust serves.

## Cutover

nginx maps `"$request_method $uri"` to a backend. Rollback is a one-line change. The current map and the order of moves are in [operations/cutover-and-rollback.md](../operations/cutover-and-rollback.md).
