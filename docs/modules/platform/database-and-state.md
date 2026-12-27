# Configuration, database and shared state (`config.rs`, `db.rs`, `state.rs`, `sql.rs`)

## Configuration

`Settings::from_env()` loads `MULEARN_RS_ENV_FILE` if set, then reads the environment. Variables already set win over the file. Every variable and default is listed in [architecture/configuration.md](../../architecture/configuration.md).

## The pool

Django opened a new MySQL connection for every request (`CONN_MAX_AGE = 0`, P4). Rust shares one pool:

| Setting | Value |
|---|---|
| Size | `MULEARN_RS_DB_MAX_CONNECTIONS`, default 32 |
| Acquire timeout | 5 s |
| Idle timeout | 5 min |
| Max lifetime | 30 min |
| On connect | session time zone UTC, utf8mb4, `max_execution_time = MULEARN_RS_DB_STATEMENT_TIMEOUT_MS` (10 s), `transaction_isolation = READ-COMMITTED` |
| On release | drain and ping within `db::RELEASE_DEADLINE` (2 s), or the connection is closed |
| TLS | used when the server offers it (sqlx `Preferred`, rustls with aws-lc-rs), the same as mysqlclient's default under Django |

TLS is not optional in practice. MySQL 8's `caching_sha2_password` needs TLS (or RSA) for a full login, and every login is a full one right after a server restart or `FLUSH PRIVILEGES`. Without TLS the service could not start until another client had logged in as the same user. The parity run after a container restart found this on 2026-12-19.

The statement deadline means one slow SELECT cannot hold a connection forever. Slow statements are logged by sqlx with the statement text.

The release deadline does the same for a connection handed back to the pool. When a request is cancelled in the middle of a query (the client hangs up, or the request times out), sqlx drains what is left of the result and pings the connection before it is used again. That check had no deadline of its own. In the load test of 2026-12-27, after a run of slow routes and CSV exports cut off mid-stream, connections never came back. The pool was smaller for every later request (a spike to 1,024 clients then got 484 answers of 500 after 5 s waits for a connection, where a fresh server got none), and the stopped server waited for the lost connections forever. `db::answered_within` now gives the check 2 s. A connection that misses the deadline is closed, sqlx logs "error from `after_release`" with the reason, `mulearn_db_release_timeouts_total` counts it, and the pool opens a new connection when it needs one. A connection a request finished with answers in well under a millisecond, so the deadline only ever closes a connection that a cancelled request left busy.

Transactions run at READ COMMITTED, the level Django sets on its own connections ([ADR 0034](../../adr/0034-read-committed-like-django.md)). Each statement sees what was committed before it started, and locking reads lock the rows they find, not the gaps between them. Under the server default (REPEATABLE READ), two users changing college at once deadlocked on a gap of the `user_organization_link.user_id` index.

## Active accounts and user locks

`db::ACTIVE` is the one definition of an active account, the users Django's default manager returns: neither `suspended_at` nor `suspended_by` is set, written `COALESCE(u.suspended_at, u.suspended_by) IS NULL` with `u` the `user` table. The one `COALESCE` keeps MySQL off the `suspended_by` index, which holds a NULL for nearly every account: through it, a scan of active users looks up every row (mu_bench's active count: 102 ms, against 15 ms as a scan). The users plan tests pin this. Queries built with `format!` write `{ACTIVE}`; SQL that is a literal or a `const` writes `concat!("… AND ", platform::active_user!())`, the same text. `db::is_active(executor, id)` answers for one account.

`db::lock_user(tx, id)` locks the user's row and says whether the account is still active (`Locked`, which must be read); a write refuses a gone account with `db::NO_USER` (ADR 0017). `db::lock_users(tx, ids)` locks many users' rows in id order, so two writes naming the same people queue instead of deadlocking.

## Listed job postings (`jobs.rs`)

`jobs::FROM`, `jobs::LISTED` and `jobs::COUNT` are the one definition of a posting a learner can open: `Active`, not deleted, of a `verified` company, and not past `expires_at` (W1-B12), compared in SQL. The one `?` is the current UTC time. `site::jobs` lists these postings and the learner home (`profile::home`) counts them; `site` already depends on `profile`, so the rule lives here rather than in either.

## Bind values (`sql.rs`)

Routes that build a `WHERE` from optional filters collect the values as `sql::Arg` (text, datetime, date, integer, boolean, nullable text) next to the SQL text, then bind them in order with `bind_args!`. Values are always bound, never written into the SQL. The events lists and the career lab use it. `sql::execute(conn, sql, args)` runs such a statement; `sql::rows(n, cols)` and `sql::repeat_row(row, n)` write the `VALUES` list of a multi-row insert, and `fetch_in`, `query_in` and `query_as_in` expand an `{ids}` list (`sql::IDS`). `user_fields::UserUpdate` writes only the `user` columns an edit sets, text or flags, in one `UPDATE`.

## Shared state

`Core` is cloned into every domain router. It holds:
- `pool`: the MySQL pool;
- `auth`: `AuthService`, the token verifier with the account-state cache;
- `media`: `MediaStore`;
- `webhooks`: the Discord dispatcher;
- `http`: one reqwest client (5 s connect, 30 s total) for the authserver;
- `django_cache`: an optional Redis connection to Django's cache. It makes Django's copies stale (IG lists, role and capability versions) and shares a few plain integers with Django (`get_int`, `set_int`: the notification badge, stored as text under django-redis's `:1:<name>` key, as Django writes it). An unreachable Redis reads as a miss and a failed write is only logged;
- `celery`: an optional connection to Django's Celery broker ([audit-and-celery.md](audit-and-celery.md));
- `settings`.

Each domain adds its own state on top: the leaderboard `Boards` refresher, the profile caches.
