# Audit rows and Celery hand-off (`audit.rs`, `audit_action.rs`, `celery.rs`)

Two ways Rust leaves a trace for the rest of μLearn: a row in Django's audit table, and a task for Django's Celery workers. Both arrive in wave 2.

## Audit rows

`system_action_log` is the trail of who did what on the task, announcement and push pages. The team activity log and the task history read it, and the IG-lead review flow finds IG-lead tasks through it (a `TASK_CREATE`, `TASK_UPDATE` or `TASK_RESUBMIT` row whose `new_data.submission_source` is `ig_lead`).

`audit::record(conn, Entry { .. })` writes one row on the caller's connection, inside the caller's transaction: the change and its audit row commit or roll back together, as in Django.

| Column | Value |
|---|---|
| `id` | a new hyphenated UUID (Django: `default=uuid.uuid4`) |
| `action_type` | `Action::as_str()`, Django's `SystemActionLog.ActionType` spelling |
| `actor_user_id`, `subject_user_id`, `ig_id` | from the entry |
| `entity_name`, `entity_id` | the table and row the entry is about (`task_list`, `broadcast_notification`, ...) |
| `old_data`, `new_data` | JSON or `NULL` |
| `remarks` | cut to 500 characters, never inside a character (Python `remarks[:500]`) |
| `created_at` | now, UTC |

**Before the task routes move to Rust**, db-scripts alter 1.99 must have run: it adds `TASK_CREATE`, `TASK_UPDATE`, `TASK_RESUBMIT` and `TASK_DELETE` to the column's ENUM. Without them MySQL (strict mode) refuses the row and the whole write fails, in Django as in Rust.

The later values Rust writes come from the alters listed in `audit_action.rs` (1.99 to 2.08). Alter 2.08 (wave 5a) appends `CAPABILITY_GRANT`, `CAPABILITY_UPDATE`, `CAPABILITY_REVOKE`, `ERROR_LOG_CLEAR`, `TASK_REPORT_STATUS`, `VOUCHER_CREATE`, `VOUCHER_UPDATE`, `VOUCHER_DELETE`, `VOUCHER_IMPORT`, `SHORT_LINK_CREATE`, `SHORT_LINK_UPDATE` and `SHORT_LINK_DELETE`; it must run before the capability writes or the wave 5a admin, voucher and link routes serve traffic.

The team pages' remarks ("Admins · 1,200 people") are built by the `notify` crate on top of `record`.

## Celery hand-off

Some routes start work that Django's Celery workers do: sending mail (`mu_celery.task.send_email`), onboarding a new user (`onboard_user`), sending a push (`mu_celery.push_tasks.send_activity_push`). Rust queues the same tasks the way Django does, so either worker can run them: Python's, or the wave 5 Rust worker (`mulearn-worker`) once a task is routed to it ([ADR 0001](../../adr/0001-rust-beside-django-route-by-route.md), [ADR 0036](../../adr/0036-rust-worker-at-least-once-due-entries-leader.md)).

`Task::new(name, args)` describes one `name.delay(*args)` call; set `kwargs` for keyword arguments.

| Call | Waits? | On failure |
|---|---|---|
| `core.celery.send(&task)` | yes, at most 500 ms | `Err(SendError)`: not configured, timeout, or Redis error |
| `core.celery.hand_off(task, label)` | no; queued in the background after the caller commits | logged under `label`, never with the arguments; the request is not affected. When 64 hand-offs are already waiting, the task is dropped and logged (Django: `MAX_PENDING_RESET_MAILS`) |
| `core.celery.hand_off_all(tasks, label)` | no; the tasks are sent one after another in one background task | as `hand_off`; the whole batch takes one of the 64 places, so one commit's pushes are queued or dropped together |

The message is exactly what Celery 5.4 writes for `delay()`: a protocol 2 envelope, JSON, base64 body `[args, kwargs, embed]`, pushed (`LPUSH`) onto the `celery` list of the broker. The broker is `MULEARN_RS_CELERY_BROKER`, or Redis database 2 on `REDIS_HOST:REDIS_PORT` (Django's `CELERY_BROKER_URL`).

The broker routes each task by name, as Django's `CELERY_TASK_ROUTES` does (`Broker::queue_for`):

| Task name | List |
|---|---|
| starts with `mulearn_rs.` (a job only Rust runs: the voucher and receipt mails) | `mulearn-rs` (`RUST_QUEUE`), always |
| a Django name listed in `MULEARN_RS_WORKER_TASKS` (comma-separated) | `mulearn-rs` |
| any other name | `celery` |

A Django task moves to the Rust worker when its name joins `MULEARN_RS_WORKER_TASKS` and Django's `CELERY_TASK_ROUTES` in the same deploy ([worker README](../worker/README.md#moving-a-task-from-python)); no producer code changes. `Task::for_rust_worker()` addresses a task to `mulearn-rs` whatever its name: the worker uses it for the messages it writes onto its own list (scheduled runs, follow-up chunks). The donate and voucher producers still call it; that is harmless, since their names route there anyway.

`Task::hidden()` keeps the arguments out of the message's display copies (`argsrepr`, `kwargsrepr`), which Flower and worker logs show. Use it for any call that carries a reset token or an address; the worker still receives the arguments.

### Checking against a real worker

`tools/celery_echo_worker.py` is a Celery worker that registers the task names above and writes each call it receives to a file. With it running on a scratch Redis database, the ignored test `celery_worker_accepts_rust_messages` (`crates/platform/tests/celery_worker.rs`) queues two tasks from Rust and checks the worker decoded the same arguments:

```
cd tools && CELERY_ECHO_BROKER=redis://127.0.0.1:6390/15 CELERY_ECHO_OUT=/tmp/echo.jsonl \
  python -m celery -A celery_echo_worker worker --pool=solo -l warning &
CELERY_ECHO_BROKER=redis://127.0.0.1:6390/15 CELERY_ECHO_OUT=/tmp/echo.jsonl \
  cargo test -p platform --test celery_worker -- --ignored
```

Last run 2026-12-20 against Celery 5.4.0 and kombu 5.7.0 (Django's versions): passed.
