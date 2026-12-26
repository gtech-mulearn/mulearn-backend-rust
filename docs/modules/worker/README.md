# worker (`mulearn-worker`)

The background-job binary: it runs the Celery tasks that moved to Rust and starts the scheduled ones (Celery beat). Wave 5c. It ports the worker and beat containers of the Django deployment (`celery -A mulearnbackend.celery worker` / `beat`), for the tasks routed to it. Python keeps every task that has not moved. The design is in [ADR 0036](../../adr/0036-rust-worker-at-least-once-due-entries-leader.md).

The crate is `crates/worker`: a library with every piece, and the binary `mulearn-worker` (`src/main.rs`), which only reads the settings and calls `worker::run::run`.

| Piece | File | What it does |
|---|---|---|
| message contract | `message.rs` | Decodes what kombu 5.x and `platform::celery` write; refuses everything else. |
| registry | `registry.rs` | Task name to handler; typed arguments; deadline and retry policy per job. |
| consumer | `consumer.rs` | Takes messages from the list, runs them, acknowledges after the handler. |
| due entries | `due.rs`, `queue.rs` | Delayed work (eta, countdown, retries) as a Redis sorted set, moved back when due. |
| scheduler | `schedule.rs`, `scheduler.rs`, `lock.rs` | UTC crontab entries, one leader, one run per slot. |
| operations | `ops.rs`, `stop.rs`, `run.rs` | `/healthz`, `/readyz`, `/metrics`; graceful stop; wiring. |
| the jobs | `jobs.rs`, `jobs/` | The registry, the scheduled jobs and the switch that enables them ([below](#scheduled-jobs)). |
| command line | `cli.rs` | `mulearn-worker run <job> [--dry-run]`. |

## Message contract

The broker is Django's: `MULEARN_RS_CELERY_BROKER`, or Redis database 2 on `REDIS_HOST:REDIS_PORT`. The worker reads only the list `mulearn-rs` (`platform::celery::RUST_QUEUE`, setting `MULEARN_RS_WORKER_QUEUE`). Python's workers never read it, and this worker never reads `celery`.

A message is a kombu Redis-transport envelope holding a Celery protocol 2 task, as Celery 5.4 writes it:

- `content-type` `application/json`, `content-encoding` `utf-8`, no `compression` header, `properties.body_encoding` `base64`;
- the body decodes to exactly `[args, kwargs, embed]` (a list, an object, an object);
- `headers.id` and `headers.task` are set; `eta` and `expires` are ISO 8601 times (an offset, or none for UTC); `retries` is a count.

Refused and dropped (counted in `mulearn_worker_dropped_total` by reason, logged by task id and name only):

| Reason | What |
|---|---|
| `too_large` | over 1 MiB |
| `undecodable` | anything above that is missing or different |
| `priority` | `properties.priority` above 0 (Python's queues have no priorities; nothing Rust serves uses them) |
| `kombu_type` | a kombu `{"__type__": ...}` value anywhere in the arguments |
| `workflow` | callbacks, errbacks, chains or chords in `embed` (not run by this worker) |
| `unknown_task` | a task name no handler serves |
| `bad_args` | arguments that do not bind to the handler's typed struct |
| `expired` | `expires` has passed |
| `running` | an exclusive job whose lock another run holds |

Keys the worker writes, all on the broker:

| Key | Type | Use |
|---|---|---|
| `mulearn-rs` | list | the queue; producers `LPUSH`, the consumer takes from the right |
| `mulearn-rs:processing:<name>` | list | messages instance `<name>` is running |
| `mulearn-rs:due` | sorted set | delayed messages, scored by due time in milliseconds |
| `sched:<job>:<slot>` | string with TTL | a scheduled slot's claim |
| `sched:<job>:last` | string | the last slot recorded for a job (seconds since 1970) |

It never touches kombu's own keys (`_kombu.binding.*`, `unacked`, `unacked_index`).

## Delivery

- **At least once.** The consumer moves a message (`BLMOVE`) into its processing list and removes it (`LREM`) only after the handler finished. A crash leaves it there; the next start of an instance with the same name returns it to the queue. Handlers must therefore be idempotent, and every instance needs a stable name of its own (`MULEARN_RS_WORKER_NAME`).
- **Delayed work.** A message whose eta is in the future, a retry, or follow-up work a handler queues for later (`ctx.queue.enqueue(&task, Some(eta))`) becomes a due entry: one atomic `ZADD` + `LREM`. A mover loop, every second, moves due entries back to the consuming end of the queue (one Lua script, 100 at a time). Nothing waits in memory, and there is no visibility timeout.
- **Deadlines and retries.** Every job declares a deadline; past it the run is cancelled. A failure is retried per the job's `Retry` policy when the error is retryable (`?` errors are; `JobError::fail` is not; a panic never is), as a due entry with `retries` counted up. Otherwise it is counted as `failed` and acknowledged.
- **Concurrency.** `MULEARN_RS_WORKER_CONCURRENCY` handlers at once per instance, each on its own task. A slow or failing handler holds only its own slot.
- **Exclusive jobs** (`const EXCLUSIVE: bool = true`) hold the MySQL named lock `mulearn-worker:<sha256 of the name>` while they run. A second run finds it held and is dropped (`running`). The lock belongs to the run's connection, so a crash frees it at once.
- **Stop.** On SIGTERM or SIGINT the instance takes no new message (a wait for one ends within a second), lets running handlers finish for up to `MULEARN_RS_WORKER_DRAIN_SECS`, then cancels the rest; their messages go back to the queue.

## Scheduler

Entries are UTC crontabs: every N minutes (N divides 60), hourly at a minute, daily at a time. A scheduled job is a registry handler started with no arguments, queued as a message on the worker's list like any other.

- One instance leads. It holds `GET_LOCK('mulearn-worker-scheduler', 0)` on a connection of its own and checks every tick (5 s) that it still does. When that connection breaks it stops scheduling and competes again; the others try every 10 s.
- Each slot runs once across instances and restarts. One Lua script claims `sched:<job>:<slot>` with `SET NX` and a TTL of twice the period (at least 10 minutes), and only if the claim is new queues the job and records the slot in `sched:<job>:last`.
- A missed **daily** slot (a deploy, every instance down) runs once at the next start, however many were missed. A job's very first start only records the current slot. Minute and hourly slots run only within half a period of their time; older ones are recorded without running.
- `MULEARN_RS_WORKER_SCHEDULER=false` keeps an instance out of the competition.

## Scheduled jobs

`jobs::plans()` lists the scheduled jobs with Django's crontab, in UTC. The worker serves all of them, but its scheduler starts only those named in `MULEARN_RS_WORKER_SCHEDULE`, a comma list of task names, empty by default. An unknown or repeated name stops the start. A job moves when it leaves Django's `CELERY_BEAT_SCHEDULE` and joins the list, in the same deploy.

`mulearn-worker run <job> [--dry-run]` runs one scheduled job once, prints what it changed and exits. A dry run does the same work in one transaction and rolls it back, so only the counts are kept; the two authserver jobs have no dry run, and the media cleanup's only counts and logs, calling nothing. An exclusive job takes its lock first and refuses while another run holds it.

Each database job runs in one transaction: its changes, the notifications it writes and the role syncs it records commit together (W5-CEL-19). Jobs that act as the system user need `SYSTEM_ADMIN_ID` naming an account, and fail without one when they have work. Nine of these jobs never ran in Django (W5-CEL-5): their first run applies every change, but writes a notification only for a row whose deadline passed in the last 48 hours, and counts the others as `quiet`. Every run logs its counts.

| Task (`mu_celery.…`) | UTC | What it does | Fixes |
|---|---|---|---|
| `org_aggregates_cron.refresh_org_aggregates` | every 15 min, exclusive | each organization's karma total and verified member count, in one statement, changed rows only | W5-CEL-12 |
| `learning_circle_aggregates_cron.refresh_learning_circle_aggregates` | every 15 min, exclusive | each circle's karma (approved karma of accepted members on its IG's tasks) and rank, in one statement | W5-CEL-12, -13, -14 |
| `alumni_cron.update_alumni_status_cron` | 00:15 | college links past their graduation year become alumni, later ones students again | |
| `intern_cron.intern_daily_status_cron` | 00:05 | ON_LEAVE on an approved leave day, the earlier status back after | W4-INT-7, -20, W5-CEL-5 |
| `intern_cron.intern_task_deadline_cron` | 00:10 | an open task past its deadline becomes OVERDUE | W4-INT-27, W5-CEL-5 |
| `intern_cron.intern_tenure_end_cron` | 18:30 | an ended tenure becomes INACTIVE, once per end date; the team's leads and the Admins are told | W4-INT-5, -7, W5-CEL-5 |
| `intern_cron.intern_monthly_review_window_cron` | 18:35 | the review window's first-day and last-day notices | W4-INT-7, W5-CEL-5 |
| `mentor_tasks.transition_mentorship_session_statuses` | every 15 min | an ended SCHEDULED session becomes COMPLETED, its mentors ATTENDED with the minutes | W5-CEL-5 |
| `mentor_tasks.expire_stale_applications` | 00:20 | an expired pending nomination becomes REJECTED; the applicant is told | W5-CEL-5, -19 |
| `mentor_tasks.expire_stale_grants` | 00:25 | an expired grant revokes its application as the revoke route does; the mentor is told | W4-MEN-25, W5-CEL-5, -19 |
| `company_tasks.expire_stale_jobs` | 00:30 | an Active posting past its expiry becomes Expired; its author is told | W5-CEL-5, -19 |
| `event_cron.transition_event_statuses_task` | 00:35 | an ended event becomes completed, a started one ongoing | W5-CEL-5 |
| `push_tasks.purge_push_logs` | 01:40 | push delivery logs older than 90 days, 5000 rows a statement | |
| `auth_token_cleanup_cron.clear_expired_auth_tokens` | hourly at :50 | asks authserver to delete expired OAuth tokens, 1000 a call, at most 10 calls | W5-CEL-17 |
| `auth_session_tasks.retry_pending_session_revocations` | every 15 min | tries the 200 oldest pending "sign out everywhere" calls again | W5-CEL-17 |
| `media_cleanup.media_cleanup` | every 30 min, exclusive | uploads past `expires_at` (PENDING, READY, FAILED) become DELETING in one statement; unattached DELETING assets go to the media worker, 100 keys a call and at most 20 calls, and only the rows of the keys it confirms are removed | |

The intern jobs compare with today's date in India. The authserver jobs (from the `feat/futuremug-sso` branch) need `AUTH_DOMAIN` and `PROTECTED_API_KEY`; keep them out of the list until that branch and authserver's internal API are live (Q8).

The media cleanup needs the five `MEDIA_*` settings; without them it logs and does nothing. `MEDIA_CLEANUP_DRY_RUN` (default true, as in Django) and `--dry-run` make it count and log only (Q10). It calls `POST {MEDIA_WORKER_URL}/internal/media/batch-delete` through `platform::media_worker` with `X-Media-Service-Key`, no redirect, 30 s a call, and trusts only the keys it sent. One statement a batch removes the confirmed rows that are still DELETING and unattached. A worker that cannot be reached, refuses or answers nonsense ends the run with nothing more removed, counted as `unavailable`; the next run tries again.

`achievement_tasks.bulk_check_and_issue_achievements` is served but not scheduled: `bulk-claim/` queues it. It checks and issues every achievement for the users with approved karma in a date range, 200 users per transaction, through `achievements::sync` (W5-CEL-3). It moves with its route.

Not ported:

- `refresh_leaderboards`: Rust serves `leaderboard/*` from its own snapshot (ADR 0006); retire it when production routes those paths to Rust.
- The three achievement crons: never scheduled (their beat entries sit inside a string literal).
- `process_achievement_event` and its `emit_*` producers: nothing calls them (Q13).
- `issue_vc_async`: no producer; users issue credentials themselves.
- `beat_test_counter`: a temporary probe; ADR 0027 keeps `public/beat-test-count/` on Django until the scheduled jobs move.

## Adding a handler or a schedule entry

1. Write the job in its module: a struct implementing `worker::registry::Job` with `NAME` (the exact Celery task name), `PARAMS` (the Python parameter names, in order), `DEADLINE`, `RETRY`, and `type Args`, a struct with `#[serde(deny_unknown_fields)]` and a field per parameter (`#[serde(default)]` for Python defaults). Positional arguments bind by `PARAMS` position, keyword arguments by name.
2. Make it idempotent. Errors must not quote argument values: the error text is logged.
3. Register it in `jobs::registry()`. A scheduled database job implements `jobs::sweep::Sweep` and goes in `jobs::plans()` with its crontab (`Plan::sweep`; `Plan::remote` for one that calls another service). The start refuses a schedule entry whose job is not registered or needs arguments, and two entries for one job.
4. Test it with a message as Django writes it (the consumer tests show how), and test that every task name a Rust producer queues is registered.

Handlers get a `Ctx`: the shared `platform::Core` (pool, settings, HTTP client), the task id, the retry count, and the queue for follow-up work.

## Moving a task from Python

In one deploy:

1. Django: add the task to `CELERY_TASK_ROUTES` with `{"queue": "mulearn-rs"}`. Every `delay()` and `apply_async()` of it then lands on the Rust list.
2. Rust producers that queue it: `Task::new(name, args).for_rust_worker()`.
3. The worker: register the handler (above), and its schedule entry if beat ran it. Remove the entry from Django's `CELERY_BEAT_SCHEDULE`.

Messages already on the `celery` list stay with Python's workers, so keep the Python task until that list holds none.

## Operations

`/healthz`, `/readyz` (MySQL `SELECT 1` and Redis `PING` within 2 s) and `/metrics` are served on `MULEARN_RS_WORKER_ADDR`. Every log line of a run carries `request_id` (the Celery task id) and `task`. The settings and metrics are in [configuration](../../architecture/configuration.md#the-worker-mulearn-worker).

## Differences from Django

| Item | Django | Rust |
|---|---|---|
| W5-CEL-1 | | The worker logs a message's task id and name only, never its arguments. |
| W5-CEL-2 | | Every message is decoded strictly and its arguments bound to a typed struct that refuses anything else; refused messages are dropped. |
| W5-CEL-6 | A task is served if its module happens to be imported. | A task is served only if `jobs::registry()` registers it. The served names are logged at start, and a schedule naming an unserved task stops the start. |
| W5-CEL-7, -8 | ETAs wait in worker memory; unacknowledged messages come back after kombu's one-hour visibility timeout. | Delayed work is a due entry in Redis and is never redelivered while it waits. An unfinished message returns only when its instance starts again. |
| W5-CEL-11 | No time limits. | Every job has a deadline; past it the run is cancelled and retried per its policy. |
| W5-CEL-12 | Cache locks with a TTL, deleted by whoever finishes. | Exclusive jobs hold a MySQL named lock for the whole run, released by the run's own connection. |
| W5-CEL-20 | A beat restart skips the slots that passed meanwhile. | The last slot per job is recorded in Redis; a missed daily slot runs once at start. |
| delivery | Acknowledged before the task runs (`acks_late` off). | Acknowledged after the handler finished: at least once. |
| W5-CEL-3 | | The bulk achievement check takes at most 31 days a run, one run at a time. |
| W5-CEL-5 | Nine scheduled jobs are never imported, so they never run. | They run; the first run's notifications go only to rows whose deadline passed in the last 48 hours. |
| W5-CEL-12 (jobs) | The aggregate crons hold a cache lock. | Both are exclusive jobs. |
| W5-CEL-13, -14 | Circle karma counts unapproved karma; ties rank in whatever order MySQL returns. | Approved karma only; ties rank by `created_at, id` (Q9). |
| W5-CEL-17 | Authserver's two maintenance jobs were reverted from the backend. | Both are registered and off until `feat/futuremug-sso` is live. The revocation retry runs every 15 minutes from :00, not at :07, :22, :37 and :52. |
| W5-CEL-19 | An expiry note fails silently, or is saved after the status in its own write. | The status change and its note commit together; a failure fails the run. |
| W4-INT-5 | A tenure end is recorded with no actor. | `action_by` is the system user (`SYSTEM_ADMIN_ID`), with role `SYSTEM`. |
| W4-INT-7 | The intern jobs take any role link. | Verified, active, unrevoked Intern or Intern Lead links only; the tenure notice goes to verified Admins. |
| W4-INT-20 | A work-from-home day puts an intern ON_LEAVE. | WFH is not leave. |
| W4-INT-27 | A task waiting for review becomes OVERDUE. | It does not. |
| task deadlines | A task whose assignee row is missing stops the run with an IntegrityError at its save; the tasks after it are never marked. | Such a task is left alone and the others are marked. |
| W4-MEN-25 | A grant expiry only deactivates the grant. | It is a full revoke, as the revoke route does it: `GRANT_REVOKED`, grants off, the Mentor role dropped when unused, an audit row. |
| — | The tenure end and the application and grant expiry jobs run as `SYSTEM_ADMIN_ID`, unset in some deployments. | Without it they fail when they have work, and change nothing. |
| media cleanup | Pages through DELETING assets with a growing `NOT IN` list of the ids seen. | Pages by `(updated_at, id)`: the same rows, no growing list. |
| media cleanup | A worker failure reports `deleted=None`, though earlier batches were removed. | It reports the rows removed so far and `unavailable=1`. |
| media cleanup | Without `MEDIA_WORKER_URL` Django does not start. | Without the `MEDIA_*` settings the job logs and does nothing. |
| media cleanup | Plain http is allowed for `localhost`, `127.0.0.1` and `::1`. | Only for `127.0.0.1`, the API's rule for `MEDIA_WORKER_URL`. |
