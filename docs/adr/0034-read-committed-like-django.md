# 0034. Rust's MySQL connections use READ COMMITTED, as Django's do

- Status: Accepted (migration team, 2026-12-18; confirmed by the owner, 2026-12-19)
- Date: 2026-12-18
- Deciders: migration team

## Context

Django's MySQL backend runs `SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED` on every connection it opens. The backend's `DATABASES` setting has no `OPTIONS`, so this default applies. Rust's pool set no level, so its transactions ran at the server default, REPEATABLE READ. The two services share one database, so they were writing it under different locking rules.

Under REPEATABLE READ, a locking read on a non-unique index locks the gap before the next index entry as well as the rows it finds. On 2026-12-18 the change-college tests hit it. Two users changed college at the same moment. Each transaction locked its user's rows of `user_organization_link` and, with them, the gap up to the next user's entries in the `user_id` index. Each then inserted its new membership into the gap the other held, and InnoDB rolled one back with a deadlock (1213). That user got a 500. The InnoDB status showed both transactions holding "X locks gap before rec" on the same `user_id` index record, each waiting for an insert-intention lock.

## Decision

- Every connection in the Rust pool sets `transaction_isolation = 'READ-COMMITTED'` when it opens, next to `max_execution_time` (`platform::db::ISOLATION`).
- Writes keep their row locks. A user's writes still lock the user row first (`platform::db::lock_user`), so one user's requests queue. `lock_user` answers `Locked::Active` or `Locked::Gone`, a `#[must_use]` value: every caller refuses an account suspended or erased by the time it holds the row.
- An integration test checks the level a pooled connection runs at.

## Consequences

- Locking reads lock only the rows they find. Gap locks remain only for foreign-key and duplicate-key checks. Writes by different users no longer deadlock on index gaps.
- Each statement in a transaction sees data committed before it started, not a snapshot taken at the transaction's first read. Every Rust transaction locks what it then reads or writes, so none relied on that snapshot. Reads outside a transaction run one statement at a time and are unaffected.
- Rust and Django now take the same kinds of locks on the shared tables.

## Alternatives considered

- **Drop the locking read in change-college only.** That fixes this route, but leaves every other Rust transaction taking gap locks that Django's never take.
- **Set the level on the server.** It would change other clients of the database too, and it is a deployment setting outside this repository.
