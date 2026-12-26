# Architectural patterns

How code in this repository is shaped, and why. Follow these patterns for new code; when a pattern does not fit, record the exception in an ADR ([documentation.md](documentation.md#decisions)).

## The system

- **Rust beside Django.** The Rust API (`mulearn-api`) serves the same URLs on the same MySQL database. nginx sends each migrated route to Rust; rollback is a one-line change ([ADR 0001](../adr/0001-rust-beside-django-route-by-route.md), [cutover-and-rollback.md](../operations/cutover-and-rollback.md)).
- **One schema, owned elsewhere.** Rust uses Django's tables. Schema changes are alter scripts in the separate `db-scripts` repository, never migrations in this one ([ADR 0007](../adr/0007-shared-database-no-schema-changes.md)).
- **The wire contract is fixed.** URLs, the `{hasError, statusCode, message, response}` envelope, field names, formats and messages stay as Django sent them ([ADR 0002](../adr/0002-keep-the-wire-contract.md), [wire-contract.md](../architecture/wire-contract.md)). A deliberate difference is listed in the module page's table of differences (headed "Differences from Django" or, on older pages, "Changes from Django").
- **Fix, don't copy.** A Django defect found while porting is fixed in Rust and recorded with an id ([ADR 0003](../adr/0003-fix-dont-copy.md)).
- **Two binaries.** `mulearn-api` (crate `server`) serves HTTP. `mulearn-worker` (crate `worker`) runs background jobs from the Celery-format Redis queue and the schedule ([modules/worker/](../modules/worker/README.md)).

The request path, the crates and the background tasks are drawn in [architecture/overview.md](../architecture/overview.md).

## Crate shape

Each domain is one crate. New code takes this shape; older crates vary (circles, events, tasks, profile and campus split by feature instead), so follow the crate you are in:

| Part | What it holds |
|---|---|
| `lib.rs` | The `//!` header (routes and rules), `pub mod` lines, the route `PREFIX`, the `<Domain>State`, `platform::auth_from_core!(<Domain>State)` and `pub fn router(state) -> Router` |
| `read.rs` | List and detail handlers and their queries |
| `write.rs` | Write handlers: thin, they call the form and the store |
| `form.rs` | Request rules: raw body in, checked struct or DRF-shaped errors out; pure, unit-tested |
| `store.rs` | Transactions: locks, rows, audit, after-commit work |
| other feature files | `export.rs`, `import/`, `mail.rs`, … |

- `server/src/lib.rs` merges every crate's router and wraps the result in the shared layers (`platform::http::with_layers`). A new crate needs a workspace member entry in the root `Cargo.toml`, a dependency in `crates/server/Cargo.toml` and one `.merge(...)` line there.
- Domain crates depend on `platform`. One domain uses another only through the owner's public functions (`tasks::karma::award`, `notify::dispatch`, the `leaderboard` snapshot), never by writing its tables directly. There are no dependency cycles.
- `platform` holds what more than one crate needs and owns no routes except `/healthz`, `/readyz` and `/metrics`. Its pieces are listed in [modules/platform/](../modules/platform/README.md).

## A handler, step by step

```rust
pub async fn create(State(st): State<VouchersState>, user: AuthUser, headers: HeaderMap, bytes: Bytes)
    -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::VoucherManage).await?;   // 1-2: who, and may they
    let body = Body::parse(&headers, &bytes)?;                               // 4: JSON or form body
    let checked = form::create(&body).map_err(Errors::into_message_error)?;  // 5: DRF rules, pure
    /* … */
    let outcome = store::issue(&st.core.pool, user.id(), Action::VoucherCreate, &[draft], now).await?; // 6
    st.core.celery.hand_off(mail::job(&issued.id, Kind::Create), "voucher mail");                      // 7
    answer(&st, &issued.id, "Voucher created successfully").await                                      // 8
}
```

1. **Authentication is an extractor** ([ADR 0005](../adr/0005-deny-by-default-auth-extractor.md)). `AuthUser`: login required, the account must exist and not be suspended. `MaybeUser`: optional, a bad token reads as anonymous. `MaybeUserStrict`: optional, but a bad token gets 403/1000 ([ADR 0031](../adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md)). No extractor: public. There is no other mode.
2. **Authorisation names a permission, never a role** ([ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md)). `core.permissions.require(&user, Permission::X)` for a yes/no; `require_somewhere` when the answer is a scope (`Access`). Grants come from verified role links in the database, never from the token's claims. `platform::permission::RULES` is the one table of who holds what, and a test keeps [roles/permission-matrix.md](../roles/permission-matrix.md) equal to it.
3. **Throttle** where Django throttled, with `platform::throttle::Limiter` (DRF's 429 answer).
4. **Parse** with `platform::form::Body` (JSON or form data, Django's rules).
5. **Validate** into a checked struct in `form.rs`. Field errors keep DRF's shape and texts.
6. **Do the work** in one transaction (below).
7. **After the commit**, start side effects: queued jobs, Discord sync, push, cache drops.
8. **Answer** with the envelope and Django's message.

Keep handlers thin: steps 5 and 6 live in their own modules so they can be tested without HTTP.

## Writes

- **One transaction per write.** Read what you will change with `SELECT … FOR UPDATE` inside it.
- **Lock order.** Lock the user row first (`platform::db::lock_user`, or `lock_users` for several, in a fixed order) before anything else ([ADR 0017](../adr/0017-lock-user-row-in-profile-writes.md)); then lock the parent entity before its children, so two writes cannot take the same locks in opposite orders. `lock_user` answers `Locked::Active` or `Locked::Gone`, a `#[must_use]` value: refuse an account that was suspended or erased while you waited.
- **Isolation is READ COMMITTED**, as Django's ([ADR 0034](../adr/0034-read-committed-like-django.md)). Do not rely on a snapshot: lock what you read and then write.
- **Audit.** A staff write records a `system_action_log` row with `platform::audit::record` in the same transaction.
- **Karma** changes only through `platform::wallet::add_karma`, in the caller's transaction. Awards for tasks go through `tasks::karma::award`, one award per user, task and entity.
- **Notifications** are collected in `notify::dispatch::Outbox` during the transaction. Its `commit(tx)` commits, then drops badges and queues pushes. (`notify::write::Outbox` is the lower layer that only writes rows and drops badges.)
- **Side effects run after the commit, never before.** `core.celery.hand_off(task, label)` queues a job in the background once the write is durable, so a rolled-back write never sends a mail. Arguments with personal data use `.hidden()`.
- **Deletion.** Accounts are soft-deleted ([ADR 0012](../adr/0012-account-deletion-is-soft-delete.md)). A row other rows use is not deleted; `platform::in_use` counts the uses and refuses ([ADR 0023](../adr/0023-location-delete-refused-while-in-use.md)).
- **Idempotency.** A request that can be retried (a payment callback, a worker job) checks whether its work is already done before doing it.

## Reads

- **No N+1 queries.** A list reads its rows in one query and each relation in one more (`IN (…)` or a join), never one query per row. `platform::paged::List::fetch` is Django's paginated list in two queries (the page and the count).
- **Stream large outputs.** Exports read pages of rows and stream them while reading the next (`platform::csv_export`), so memory stays flat whatever the size.
- **One rule per concept.** Search boxes use `platform::search` (accent-insensitive, one rule everywhere). Paging parameters use `platform::pagination`. Event visibility uses the `events` crate's rule ([ADR 0030](../adr/0030-one-event-visibility-rule.md)).
- **Deterministic order.** Every `ORDER BY` ends with a unique column.
- **Scope by caller.** A query for "my" rows filters on the caller's id from the token, never on an id from the request body.

## Caching

- In-process caches use `moka` (`platform::memo::get_or_build` for build-once values). Data users see may be up to 60 s stale ([ADR 0016](../adr/0016-sixty-second-freshness.md)), except where ADR 0016 lists a longer time (the karma feed, 1 h) or Rust keeps Django's own TTL (the IG list 10 min; campus analytics and the mentors overview 15 min). Anything longer needs an ADR.
- The leaderboard serves from an in-memory snapshot rebuilt every 60 s and swapped atomically ([ADR 0006](../adr/0006-in-memory-ranked-snapshot.md)).
- Django's Redis cache (`platform::django_cache`) holds what both systems must see: keys both bump or delete when data changes (the per-user role version, the IG list), and short-lived values (email verification codes, job-view dedupe marks).

## Time

- Compute and store in UTC ([ADR 0026](../adr/0026-days-and-months-stay-utc.md)). Format output with `platform::time` (`drf_datetime` is Django's format). Indian time appears only where a module's doc says so (mail text, for example).
- Take "now" once per request and pass it down; pure functions take time as a parameter so tests can pin it.

## Configuration

- Rust reads Django's environment variable names, so one `.env` drives both; Rust-only settings are `MULEARN_RS_*` ([configuration.md](../architecture/configuration.md)).
- Settings are read once at start into `platform::config::Settings`. Invalid or half-set configuration stops the process at start (the five `MEDIA_*` settings are all or none), rather than failing on the first request.
- A new setting is documented in configuration.md in the same commit.

## Outbound calls

- Use `core.http` (pooled, with timeouts). Every base URL is a setting, so tests and parity point it at a local fake.
- Send `x-request-id` on calls to μLearn's own services (the authserver), as `identity` does ([ADR 0018](../adr/0018-request-id-on-every-request.md)).
- Treat responses as untrusted: check status and shape, bound sizes, and map a failure to a defined answer (often 503 `Unavailable`), never a panic.

## Background jobs

- Jobs are Celery protocol messages on Redis, so Django and Rust producers and workers interoperate during the cutover. `MULEARN_RS_WORKER_TASKS` lists the Django task names the Rust worker serves.
- Delivery is at least once and scheduled entries run on one elected leader ([ADR 0036](../adr/0036-rust-worker-at-least-once-due-entries-leader.md)): **every job handler is idempotent**.
- A job reads current state when it runs (it skips a voucher deleted since it was queued, for example) instead of trusting a snapshot in its arguments.
- Adding a handler or a schedule entry: [modules/worker/README.md](../modules/worker/README.md#adding-a-handler-or-a-schedule-entry).

## Security patterns

- Deny by default (the extractor), permissions by name (the rules table), roles from verified database links.
- Validate every input with limits: field lengths, numeric ranges, body size (`DefaultBodyLimit` per route), spreadsheet limits (`platform::sheet_rows`).
- Short-lived proofs use `platform::signed` (purpose-bound, expiring, compared in constant time).
- Exact comparisons happen in Rust, not in collation-folding SQL ([code-standards.md](code-standards.md#sql)).
- Public docs, code comments and commit messages name a security defect by its number only ([documentation.md](documentation.md#security-findings)).

## Django compatibility helpers

When Rust must answer exactly as Django did, use the shared helpers rather than re-deriving Python's behaviour:
- `platform::py`: Python truthiness, `strip()`, `str()`, `int()`;
- `platform::py_json`: `json.dumps` output with Python's defaults;
- `platform::time` and `platform::dateparse`: DRF datetime text and Django's ISO date filters;
- `platform::envelope`: every failure shape Django's `CustomResponse` produced, including 403 with `statusCode` 1000 for a missing or bad token.

## Observability

- Every request has an id, logged on every line of its span and returned in `x-request-id` ([ADR 0018](../adr/0018-request-id-on-every-request.md)). A spawned task keeps it only with `.instrument(Span::current())` ([code-standards.md](code-standards.md#async-and-blocking-work)). Known gaps: the Celery hand-off (`platform/src/celery.rs`), the CSV export stream (`platform/src/csv_export.rs`) and the KKEM bulk sync (`integrations/src/kkem/bulk.rs`).
- `/metrics` has per-route request counts and latency histograms and a panic counter; `/healthz` and `/readyz` are for the load balancer ([http-and-telemetry.md](../modules/platform/http-and-telemetry.md)).
- A 500 logs its cause under a random `error_id` that the client also receives.
