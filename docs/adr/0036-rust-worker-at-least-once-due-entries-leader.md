# 0036. The Rust worker: its own list, acknowledgement after the handler, due entries, one scheduler leader

- Status: Accepted (migration team, 2026-12-26)
- Date: 2026-12-26
- Deciders: migration team

## Context

Wave 5 moves the Celery tasks and the beat schedule to Rust. Django's worker reads one Redis list, `celery`, acknowledges each message before running it, keeps ETAs in worker memory, and relies on kombu's one-hour visibility timeout to bring back unacknowledged messages. Beat keeps its schedule file inside its container. Several items in discovery D come from that model: long ETAs are redelivered every hour (W5-CEL-8), the quiet-hours deferral spins (W5-CEL-7), there are no time limits (W5-CEL-11), aggregate locks are deleted by whoever finishes (W5-CEL-12), and a beat restart skips slots (W5-CEL-20). Python producers keep writing kombu messages until every route that queues a task has moved, so Rust must read what kombu writes. Production may run two instances of everything.

## Decision

- **Own list.** `mulearn-worker` reads only the list `mulearn-rs` on Django's broker (Redis database 2). A task moves by one `CELERY_TASK_ROUTES` entry in Django and its name in `MULEARN_RS_WORKER_TASKS` for the Rust producers, in the same deploy. Python's workers never see Rust's tasks, and the other way round.
- **Strict contract.** The worker decodes Celery protocol 2 as kombu 5.x and `platform::celery` write it. It refuses priorities above 0, kombu-typed values, workflows and messages over 1 MiB. Arguments bind to a typed struct per task that refuses anything else (W5-CEL-2). It logs a message's task id and name only (W5-CEL-1).
- **At least once.** A message moves (`BLMOVE`) into the instance's processing list and leaves it only after the handler finished. The next start of an instance with the same name returns what it left there. Handlers are idempotent.
- **Due entries.** Every delayed message (eta, countdown, retry, deferral) is an entry in the sorted set `mulearn-rs:due`, scored by due time. A mover loop moves due entries back to the queue in one Lua script. Nothing waits in memory, and there is no visibility timeout.
- **Deadlines and retries per job** in a registry that maps each task name to its handler (W5-CEL-6, -11).
- **Exclusive jobs** hold a MySQL named lock on their run's connection (W5-CEL-12).
- **One scheduler leader.** Every instance may run the scheduler; the one holding `GET_LOCK('mulearn-worker-scheduler', 0)` on a dedicated connection leads. Each slot is claimed with `SET NX` on `sched:<job>:<slot>` (with a TTL) in the same Lua script that queues the job and records `sched:<job>:last`. A missed daily slot runs once at start (W5-CEL-20). The record lives in Redis: no table and no schema change.

## Consequences

- A crash or a deploy never loses a message that was taken, and never redelivers one that waits for its time. A handler may run twice after a crash, so every handler must be idempotent; the module guide says so and each job lane tests it.
- Each instance needs a stable, distinct name; a name that never starts again leaves its unfinished messages in its processing list until an operator moves them back.
- Two leaders during a failover cannot both run a slot: the claim decides. A leader whose MySQL connection breaks stops scheduling at its next tick.
- Moving a task is a routing change, reversible by removing the route, as long as Python keeps the task until its list is empty. Rust producers route by name the same way: `MULEARN_RS_WORKER_TASKS` lists the Django task names that moved, and `mulearn_rs.*` jobs always go to the Rust list (wave 5c; [worker README](../modules/worker/README.md#moving-a-task-from-python)).
- The broker now holds Rust's state too (queue, due entries, schedule records), so Redis persistence becomes an operations requirement.

## Alternatives considered

- **Share the `celery` list with Python's workers.** Either side could take the other's tasks; every task would have to exist on both sides at once.
- **Acknowledge before running, as Django does.** A crash loses the message.
- **Keep ETAs in memory with a visibility timeout.** This is the W5-CEL-8 behaviour: every timeout redelivers a waiting message, and a stop loses or duplicates it.
- **A schedule table in MySQL.** It needs a schema change. Redis already holds the claim, and one script can record the slot and queue the job together, which a table cannot.
- **Redis locks for the leader.** They need a TTL and renewal. A MySQL named lock belongs to its connection and ends with it, with nothing to renew.
