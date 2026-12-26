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
| the jobs | `jobs.rs` | The registry and schedule production serves. Empty in the scaffold; each job lane adds its own. |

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

## Adding a handler or a schedule entry

1. Write the job in its module: a struct implementing `worker::registry::Job` with `NAME` (the exact Celery task name), `PARAMS` (the Python parameter names, in order), `DEADLINE`, `RETRY`, and `type Args`, a struct with `#[serde(deny_unknown_fields)]` and a field per parameter (`#[serde(default)]` for Python defaults). Positional arguments bind by `PARAMS` position, keyword arguments by name.
2. Make it idempotent. Errors must not quote argument values: the error text is logged.
3. Register it in `jobs::registry()`. For a scheduled job, add an `Entry` to `jobs::SCHEDULE`. The start refuses a schedule entry whose job is not registered or needs arguments, and two entries for one job.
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
