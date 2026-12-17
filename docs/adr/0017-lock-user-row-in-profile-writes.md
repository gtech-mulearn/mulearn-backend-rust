# 0017. Every profile write locks the user's row first

- Status: Accepted
- Date: 2026-12-17
- Deciders: migration lead

## Context

The per-operation benchmark sends 16 concurrent requests per operation. Each write operation uses one user, which is what a double-clicked save or a retrying mobile client does. Results for `PATCH dashboard/profile/ig-edit/`:

| Backend | 200 | 500 |
|---|---|---|
| Django | 31% | 69% |
| Rust (before the fix) | 2% | 98% |

The Rust 500s were MySQL error 1213 (deadlock). Each IG edit transaction deletes and re-inserts the user's learner links, then the IG-named role links. Two such transactions take gap and record locks in different orders and deadlock. Django has the same flaw. It fails less often only because its statements are not in one transaction, and that is a different bug (B19: a failure halfway leaves roles that do not match the groups).

Two other writes had the same shape:
- the socials edit, where two first-time saves could both insert a `socials` row;
- the profile PATCH with `communities`, which replaces organisation links.

## Decision

Each profile write transaction starts with `SELECT id FROM user WHERE id = ? FOR UPDATE` (`profile::users::lock`). Writes by one user queue behind that lock. Writes by different users do not contend.

Three integration tests (`crates/server/tests/api/concurrency.rs`) send 12 identical saves at once to each route. They check that every answer is 200 and the rows are consistent: one learner link per group, one socials row, one link per community. They failed before the fix and pass after it.

## Consequences

- Concurrent saves by one user succeed one after another. The extra cost is one indexed row lock per write.
- Every future write that changes several of a user's rows must take the same lock first. It goes in the module checklist for later waves.
- Django still deadlocks. If these routes ever move back, the flaw returns.

## Alternatives considered

- **Retry on 1213.** It hides the contention, and retries can deadlock again under load.
- **Advisory locks (`GET_LOCK`).** Session-scoped and easy to leak through a pool. A row lock ends with its transaction.
- **SERIALIZABLE isolation.** It turns reads into locking reads everywhere and raises deadlock rates.
