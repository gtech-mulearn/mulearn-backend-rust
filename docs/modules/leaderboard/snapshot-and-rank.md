# Ranked snapshot and profile rank (`snapshot.rs`, `refresh.rs`, `peers.rs`, `repo.rs`)

The snapshot holds every ranked board and the sorted wallet data in memory. A background task rebuilds it on a fixed interval; requests only read it. The four student and college boards are served from it ([boards.md](boards.md)), and the profile module reads it for a person's `rank` and `percentile`.

Design decision: [ADR 0006](../../adr/0006-in-memory-ranked-snapshot.md). Freshness bound: [ADR 0016](../../adr/0016-sixty-second-freshness.md).

## Routes

None of its own. It is read by:

| Method | Path | Who may call | Reads |
|---|---|---|---|
| GET | `leaderboard/students/`, `students-monthly/`, `college/`, `college-monthly/` | public | the boards |
| GET | `dashboard/profile/user-profile/` | owner | `rank`, `percentile` |
| GET | `dashboard/profile/user-profile/{muid}/` | public profile | `rank`, `percentile` |

## Behaviour

### What a build loads

`Snapshot::load` (`snapshot.rs:196`) runs eight queries at once (`tokio::try_join!`) on the shared pool:

| Query (`repo.rs`) | Rows | Becomes |
|---|---|---|
| `students_all_time` | eligible students in board order | `students` |
| `students_monthly` | eligible students with a positive total this UTC month | `students_monthly` |
| `colleges_all_time` | every College organization | `colleges` |
| `colleges_monthly` | Colleges with counted karma this month | `colleges_monthly` |
| `first_colleges` | `(user_id, College title)` for every College link, by user, then link id | `institutions` |
| `wallets` | every wallet: `user_id`, `karma`, `updated_at`, `created_at` | `wallet_karma`, `peers` |
| `staff_links` | distinct `(user_id, title, verified)` of `Mentor` and `Enabler` role links not taken back and not expired | `peers` |
| `active_users` | number of users not suspended | `active_users` |

The board queries, their eligibility and their order are described in [boards.md](boards.md).

### Build steps

1. Take the current UTC time and its month range (`platform::time::month_range`).
2. Run the eight queries. If any fails, the whole build fails.
3. In one blocking task:
   - list `MEDIA_ROOT/user/profile/` once for the picture flags;
   - keep the first College title per user, with each title stored once (`Institutions`);
   - split the wallets into the three peer groups (`Peers::build`);
   - sort every wallet's karma ascending (`wallet_karma`);
   - build the four boards as columns, each with its folded search buffer. A student board keeps ids, muids, names, karma, an institution index, a picture flag and a map from user id to row; a college board keeps ids, codes, titles, karma and a student count;
   - serialize the four top-20 responses (`TopBodies`).
4. Swap the new snapshot in (`ArcSwapOption::store`) and mark the holder ready.

The snapshot also records `month` (`YYYY-MM`) and `built_at`.

### Reading

`Boards::get()` (`refresh.rs:45`):
- loads the current snapshot without a lock. The request keeps its `Arc` until it ends; an old snapshot is freed when its last reader is done;
- if the snapshot's `month` is not the current UTC month, wakes the refresher at once and still returns the old snapshot;
- before the first build has finished, waits for it. The wait ends with a 500 after 60 s, or earlier with a 504 when the request deadline passes (`MULEARN_RS_REQUEST_TIMEOUT_SECS`, 30 s by default).

### Failures

| Event | What happens |
|---|---|
| A build fails | The previous snapshot stays in place. `mulearn_leaderboard_build_failures_total` goes up by one, and an error is logged (`leaderboard snapshot rebuild failed`, with the count of failures in a row). |
| Retry after a failure | The next try comes 5 s times the number of failures in a row later (5 s, 10 s, 15 s, …), capped at the interval (`refresh.rs:92`). |
| The pool is closed (shutdown) | The refresh task logs `the pool is closed; the leaderboard refresh stops` and ends, instead of retrying against the closed pool. |
| A build succeeds | Its duration goes to the histogram `mulearn_leaderboard_build_seconds`, and an info line `leaderboard snapshot rebuilt` logs `seconds` and the sizes of both student boards. The failure count resets. |
| The picture directory cannot be read | A warning is logged. The build goes on, and that snapshot shows no pictures. |
| A query runs too long | Every pool connection sets `max_execution_time` (`MULEARN_RS_DB_STATEMENT_TIMEOUT_MS`, 10 s by default), so a slower query fails the build. |

While builds keep failing, the served data keeps getting older. The failure counter and the error log show it.

### Build time and size

Neither the code nor the docs record how long a build takes. The `mulearn_leaderboard_build_seconds` histogram and the `seconds` field of the log line give it per build. ADR 0006 records about 48 MB peak RSS for the whole process at 50,000 users.

## Profile rank

`profile::karma::rank` (`crates/profile/src/karma.rs:139`) picks the first rule that applies:

1. The person is on the all-time student board of the snapshot: `rank` is their board position (`StudentBoard::rank_of`).
2. The person has no wallet: `rank` is `null`.
3. The person has a `Mentor` role link, in any state but taken back or expired (ACC-6): if one of their `Mentor` links is verified, `rank` is their position among the wallets of people with a verified `Mentor` link. If none is verified, `rank` is `null`.
4. Otherwise, the person has an `Enabler` role link, in the same states: the same rule with `Enabler`.
5. Otherwise: their position among the wallets of people with no `Mentor` or `Enabler` link at all.

Notes:
- `Mentor` is checked before `Enabler`. A person with both links is ranked among Mentors, or gets `null` when their `Mentor` link is not verified.
- An unverified `Mentor` or `Enabler` link does not fall through to rule 5. It gives `null`.
- Link state means `verified`. `is_active` is not read, here or in the peer groups.
- A position in a group is 1 + the number of wallets in that group strictly ahead of the person's wallet (`PeerBoard::rank`, `peers.rs:56`). A wallet is ahead when it has more karma; or the same karma and a later `updated_at`; or both equal and an earlier `created_at`. Wallets equal on all three share a position.
- The three groups are built by `Peers::build` (`peers.rs:100`). Like Django, they do not leave out the wallets of suspended users.

## Percentile

`profile::karma::percentile` (`crates/profile/src/karma.rs:160`):

```
percentile = 100 - below * 100 / active_users
```

- `below` is the number of wallets with strictly less karma than the person (`Snapshot::wallets_below`, a binary search over `wallet_karma`). Every wallet counts.
- `active_users` is the number of users who are not suspended, counted at the build.
- The person's karma is their live wallet karma, or 0 with no wallet.
- The result is a JSON float, as in Django (for example `97.5`). With no active users it is the integer `0`.

## Roles

- **Caller:** roles play no part in the snapshot. Access to the profile routes is described in [profile/](../profile/README.md).
- **Subject, rank:** the role titles `Student`, `Mentor` and `Enabler` decide the rule (see [Profile rank](#profile-rank)). `Student` matters through eligibility for the student board, which takes priority over every other role: a Student who is also a Mentor gets their student board position.
- **Subject, percentile:** roles play no part.

The role catalogue is in [roles/](../../roles/README.md).

## Data

Read only. Besides the board tables listed in [boards.md](boards.md#data), each build reads:

| Table | Columns |
|---|---|
| `wallet` | `user_id`, `karma`, `updated_at`, `created_at` (every row) |
| `user_role_link`, `role` | `user_id`, `role_id`, `verified`; `id`, `title` (`Mentor` and `Enabler` only) |
| `user` | `suspended_at`, `suspended_by` (count of active users) |

The profile routes read the person's own wallet and role links live, in their own queries.

## Caching and freshness

- One `Boards` holder per process, shared by the leaderboard and profile routes (`crates/server/src/lib.rs:14-15`). Each process builds its own snapshot.
- The next build starts one interval after the previous one ends (`MULEARN_RS_BOARD_REFRESH_SECS`, 60 s by default), or at once when a request sees a new UTC month. Board positions, peer groups, `wallet_karma` and `active_users` are at most about one interval plus one build old ([ADR 0016](../../adr/0016-sixty-second-freshness.md)).
- The person's own wallet is read live; other wallets come from the snapshot. For up to one interval after the person's karma changes, their old wallet can count once in the comparison.
- Builds never run on the request path, so there is no stampede: one build per interval per process, whatever the traffic.

## Changes from Django

| # | Django on `dev` | Rust |
|---|---|---|
| P3 | `api/dashboard/profile/profile_serializer.py:166` (rank) and `:287` (percentile) run counting queries for every profile view. | Binary searches over the snapshot's sorted columns. |
| B1 | `profile_serializer.py:173` and `:289` read the wallet of a user who may have none. | Fixed. With no wallet, `rank` is the student board position if there is one, else `null`; the percentile uses karma 0. |

Other differences:
- Django kept the active-user count in its cache for 5 minutes (`profile_serializer.py:142`). Rust counts it at each build.
- Django refreshed cached boards with a Celery task (`mu_celery/leaderboard_cron.py`) and rebuilt on a cache miss behind a lock (`api/leaderboard/leaderboard_view.py:51`). For the routes Rust serves, the in-process refresher replaces both, and a request never builds a board.

Unchanged: the order of the rank rules (`profile_serializer.py:166`), the student board order with its ties (`api/leaderboard/boards.py:142`), the "ahead" ordering of the peer groups, which links pick a group and which decide the rank, and the percentile formula.

## Tests

- `refresh.rs`: `readers_get_an_error_not_a_hang_when_every_rebuild_fails` (every build fails and backs off; the waiting reader gets an internal error, not a hang); `a_stale_month_wakes_the_refresher` (an old-month snapshot is still served and the refresher is woken).
- `snapshot.rs`: `board_keeps_order_and_indexes_ranks`, `institutions_take_the_first_link`, and the doc test on `Snapshot::wallets_below`.
- `peers.rs`: `groups_follow_the_role_links` (an unverified `Mentor` link is in neither the Mentor group nor the "others" group), `ties_break_on_updated_then_created`, and the doc test on `PeerBoard::rank`.
- `crates/profile/src/karma.rs`: `rank_rules` (verified Mentor, unverified Mentor, a Student off the board, no wallet, no users) and the doc test on `percentile`.
- `crates/server/tests/api/leaderboard.rs::first_requests_wait_for_the_first_snapshot`: a board request and a profile request sent before the first build both succeed; with a 1 s interval, the boards still answer 200 while later builds replace the snapshot.
- `crates/server/tests/api/profile_read.rs::public_and_own_profiles_agree`: a student on the board has a numeric `rank` and a `percentile`.
- Parity (`tools/parity.py`) compares profiles of users with and without wallets; floats must agree within `1e-9`. In the recorded run (`bench/results/parity.json`), every profile that both sides answered had the same `rank` and `percentile`. Django failed on the users without a wallet (B1, rule `r_b1`).
