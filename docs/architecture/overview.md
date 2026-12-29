# Architecture overview

## The system

```
        clients: dashboard (React), mobile app (Flutter), Discord bot
                               │
                               ▼
                         nginx (proxy)
                               │
                               ▼
                 ┌───────────────────────────┐
                 │ mulearn-api  :8200        │──► authserver (login, tokens)
                 │                           │──► Discord webhook (bot sync)
                 └───┬───────────────┬───────┘──► media worker, partners
     one bounded pool│               │ jobs, cache
                     ▼               ▼
                 ┌────────┐      ┌───────┐
                 │ MySQL  │      │ Redis │
                 └────────┘      └───┬───┘
                     ▲               │ queue
                     │               ▼
                 ┌───┴───────────────────────┐
                 │ mulearn-worker  :9201     │──► SMTP, Discord, FCM
                 └───────────────────────────┘
```

- **One database.** The API and the worker share one MySQL schema. It is kept in the `db-scripts` repository; this one makes no schema changes ([ADR 0007](../adr/0007-shared-database-no-schema-changes.md)).
- **Tokens.** The authserver signs access tokens with the shared `SECRET_KEY`; the API verifies them ([auth-and-tokens.md](../modules/platform/auth-and-tokens.md)).
- **Configuration** comes from environment variables, or an `.env` file ([configuration.md](configuration.md)).
- **Responses.** Every route answers with the same JSON envelope ([wire-contract.md](wire-contract.md)).

## Crates

The workspace builds two binaries from 33 crates. Every crate has a page under [modules/](../modules/).

```
server (bin: mulearn-api)        worker (bin: mulearn-worker)
  └── every domain crate's router    └── job handlers, scheduler, mail templates
        └── platform (shared runtime; used by every crate)
```

| Group | Crates |
|---|---|
| Binaries | `server` (wires every router into `mulearn-api`; holds the API test suite), `worker` (`mulearn-worker`: queue consumer, scheduler, jobs) |
| Shared runtime | `platform`: envelope and errors, tokens and auth extractors, permissions, forms, pagination and search, SQL helpers, audit, wallet, throttles, signed tokens, job broker, media, PDF, QR and spreadsheets, HTTP layers, telemetry ([modules/platform/](../modules/platform/README.md)) |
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

1. nginx forwards the request with `X-Request-Id`.
2. The [HTTP layers](../modules/platform/http-and-telemetry.md) run, from the outside in:
   - the request id is kept, or one is generated;
   - a tracing span opens with the method, path and request id;
   - panics are caught and become the 500 envelope;
   - a deadline applies (`MULEARN_RS_REQUEST_TIMEOUT_SECS`, 30 s);
   - metrics are recorded per route.
3. axum matches the route. An unknown path gets the JSON 404 envelope.
4. The handler's arguments are extracted. If the handler takes `AuthUser`, the token is checked and the account must exist and not be suspended. A handler without an auth extractor is public. `MaybeUser` and `MaybeUserStrict` serve the few routes that answer both ([patterns.md](../engineering/patterns.md#a-handler-step-by-step), [ADR 0031](../adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md)). See [ADR 0005](../adr/0005-deny-by-default-auth-extractor.md).
5. The handler validates input ([forms](../modules/platform/forms.md)), calls the domain code and runs SQL through the shared pool (UTC sessions, a per-statement deadline).
6. The response is the μLearn envelope. Errors are `ApiError` values rendered in the same envelope.

## Background work inside the process

| Task | Interval | Purpose |
|---|---|---|
| Leaderboard refresher | 60 s (`MULEARN_RS_BOARD_REFRESH_SECS`) | Rebuilds the ranked snapshot. Readers swap to it atomically. |
| Discord webhook dispatcher | on demand | Delivers bot sync messages off the request path, with retries. |
| Caches (moka) | per cache | Account state 60 s, mentor boards 60 s, karma feed 1 h per month, level catalogue 1 min. |

Redis also holds values that live briefly or are shared between instances: the interest-group list version, role versions, email verification codes and job-view dedupe marks.

Slow or retryable work (mails, push, posters) goes to `mulearn-worker` through a Redis queue, and the worker's scheduler starts the timed jobs. `MULEARN_RS_WORKER_TASKS` and `MULEARN_RS_WORKER_SCHEDULE` choose which tasks and schedules the worker owns; both are empty by default ([modules/worker](../modules/worker/README.md)).
