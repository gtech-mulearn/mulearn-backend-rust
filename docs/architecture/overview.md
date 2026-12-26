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
          one bounded pool│       │     │ outbound │       │ Celery queues (moved jobs: worker)
                          ▼       │     ▼          ▼       ▼
                  ┌─────────────┐ │  ┌───────────────┐  ┌───────┐
                  │ MySQL (one  │◀┼──│ authserver     │  │ Redis │◀── Rust shares some Django
                  │ shared DB)  │ │  │ (login, tokens)│  │       │    cache keys (see below)
                  └─────────────┘ │  └───────────────┘  └───────┘
                                  ▼
                       Discord webhook (bot sync), media files
```

- **One database.** Rust reads and writes the same MySQL schema Django uses. There are no schema changes and no data migration. A route can move back to Django at any time without losing data. See [ADR 0007](../adr/0007-shared-database-no-schema-changes.md).
- **Same tokens.** The authserver signs access tokens with the shared `SECRET_KEY`. Rust checks them exactly as Django does, so a token is valid in Rust if and only if it is valid in Django. See [modules/platform/auth-and-tokens.md](../modules/platform/auth-and-tokens.md).
- **Same configuration.** Rust reads Django's environment variable names (`DATABASE_*`, `SECRET_KEY`, `AUTH_DOMAIN`, …), so one `.env` drives both. See [configuration.md](configuration.md).
- **Same responses.** Every route keeps Django's URL, JSON envelope, field names and messages. See [wire-contract.md](wire-contract.md).

## Crates

The workspace builds two binaries from 33 crates. Every crate has a page under [modules/](../modules/).

```
server (bin: mulearn-api)        worker (bin: mulearn-worker)
  └── every domain crate's router    └── job handlers, scheduler, mail templates
        └── platform (shared runtime; used by every crate)
```

| Group | Crates |
|---|---|
| Binaries | `server` (wires every router into `mulearn-api`; holds the API test suite), `worker` (`mulearn-worker`: Celery-format queue consumer, scheduler, jobs) |
| Shared runtime | `platform`: envelope and errors, tokens and auth extractors, permissions, forms, pagination and search, SQL helpers, audit, wallet, throttles, signed tokens, Celery broker, media, PDF, QR and spreadsheets, HTTP layers, telemetry ([modules/platform/](../modules/platform/README.md)) |
| Identity and accounts | `identity` (login proxies), `accounts` (signup, onboarding, self-erasure, referrals), `email_verification`, `users`, `profile` |
| Learning | `tasks`, `achievements`, `groups` (interest groups), `circles` (learning circles), `leaderboard`, `notify`, `calendar`, `events` |
| Organisations and people | `orgs`, `campus`, `roles`, `mentors`, `companies`, `interns`, `career_lab`, `projects` |
| Content and site | `catalog` (reference data), `site` (public reads and media routes), `media_content`, `comics`, `links` |
| Admin and partners | `admin`, `vouchers`, `donate`, `integrations` (KKEM, QSeverse) |

Every domain crate has the same shape ([engineering/patterns.md](../engineering/patterns.md#crate-shape)):
- `lib.rs`: the route table in its header, the router and the state;
- per-feature files for reads, writes, request rules and transactions;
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
4. The handler's arguments are extracted. If the handler takes `AuthUser`, the token is checked and the account must exist and not be suspended. A handler without an auth extractor is public. `MaybeUser` and `MaybeUserStrict` serve the few routes that answer both, as Django did ([patterns.md](../engineering/patterns.md#a-handler-step-by-step), [ADR 0031](../adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md)). See [ADR 0005](../adr/0005-deny-by-default-auth-extractor.md).
5. The handler validates input with DRF's rules ([forms](../modules/platform/forms.md)), calls the domain code and runs SQL through the shared pool (UTC sessions, a per-statement deadline).
6. The response is the μLearn envelope. Errors are `ApiError` values with the same JSON Django sent.

## Background work inside the process

| Task | Interval | Purpose |
|---|---|---|
| Leaderboard refresher | 60 s (`MULEARN_RS_BOARD_REFRESH_SECS`) | Rebuilds the ranked snapshot. Readers swap to it atomically. |
| Discord webhook dispatcher | on demand | Delivers bot sync messages off the request path, with retries. |
| Caches (moka) | per cache | Account state 60 s, mentor boards 60 s, karma feed 1 h per month, level catalogue 1 min. |

Rust also shares keys in Django's Redis cache, through `platform::django_cache`. When it changes data that Django caches, it bumps or deletes Django's keys (the IG list, role versions and others). It also stores values that live briefly, such as email verification codes and job-view dedupe marks.

Background jobs run on `mulearn-worker`. A Django task moves there when its name is listed in `MULEARN_RS_WORKER_TASKS` (and Django routes it to the `mulearn-rs` queue); a scheduled job moves when it leaves Celery beat and joins `MULEARN_RS_WORKER_SCHEDULE`. Both lists are empty by default, so deploying the worker changes nothing until a task is moved ([moving a task](../modules/worker/README.md#moving-a-task-from-python)). The Django leaderboard cron is no longer needed for the routes Rust serves.

## Cutover

nginx maps `"$request_method $uri"` to a backend. Rollback is a one-line change. The current map and the order of moves are in [operations/cutover-and-rollback.md](../operations/cutover-and-rollback.md).
