# Karma breakdown, rank and percentile (`karma.rs`)

Three parts of the profile answer that need more than a column read: `karma_distribution`, `rank` and `percentile`. The file has pure functions and one query function. It has no routes.

## Routes

None of its own. `GET dashboard/profile/user-profile/` and `GET dashboard/profile/user-profile/{muid}/` call it ([profile.md](profile.md)), and the learner home calls the rank ([home.md](home.md)). Access is decided there.

## Behaviour

### Breakdown

`distribution(pool, user_id)` (`karma.rs:65`) runs two queries concurrently:

1. One grouped query over the user's **approved** karma logs (`appraiser_approved = 1`), joined with the task, its task type, event, interest group and level (`BREAKDOWN`, `karma.rs:39`). Each log goes into exactly one bucket, by the first rule that applies:

   | Bucket | Rule |
   |---|---|
   | `event` | the task has an `event_id` |
   | `ig` | the task has an `ig_id` |
   | `intern` | the task's hashtag starts with `#intern-` (case-sensitive), or the task's creator has an active `Intern` or `Intern Lead` role link |
   | `general` | anything else |

2. The sum of the user's `intern_karma_activity_log` rows. That table has no approval flag, so every row counts.

`breakdown(rows, intern_log)` (`karma.rs:109`) builds:

```json
{
  "events":  [{"event_id": "…", "event_title": "…", "event_type": "…", "karma": 40}],
  "ig":      [{"ig_id": "…", "ig_name": "…", "ig_code": "…", "karma": 120}],
  "intern":  {"karma": 13},
  "general": [{"category": "<task type title>", "karma": 2}],
  "level":   [{"level_id": "…", "level_name": "…", "karma": 175}]
}
```

- Each list is summed per key and sorted by karma, highest first. Equal totals keep the order of the grouped query, which is sorted by bucket, event, group, task type and level.
- `intern.karma` is the `intern` bucket plus the intern-log total.
- `level` sums every bucket by the level of the task. Tasks with no level form one entry with `null` id and name.

### Rank

`rank(snap, user_id, wallet, links)` (`karma.rs:139`) applies the first rule that fits:

| # | Condition | `rank` |
|---|---|---|
| 1 | The user is on the all-time student board | the board position |
| 2 | The user has no wallet | `null` |
| 3 | The user has any `Mentor` link | position among wallets of users with a verified `Mentor` link, if one of the user's `Mentor` links is verified; otherwise `null` |
| 4 | The user has any `Enabler` link | the same, with `Enabler` |
| 5 | Anyone else | position among wallets of users with no `Mentor` or `Enabler` link at all |

The wallet's key comes from `wallet_key(karma, updated_at, created_at)`, the three wallet columns of a `LEFT JOIN`: `None` (no wallet) when any is `NULL`. The profile view and the learner home ([home.md](home.md)) both call `rank` this way, so they show the same rank.

A position is 1 plus the number of wallets strictly ahead. A wallet is ahead when it has more karma, or the same karma and a later `updated_at`, or both equal and an earlier `created_at`. Two wallets equal on all three share a rank. All four boards are sorted columns in the snapshot, so each lookup is a binary search ([snapshot-and-rank.md](../leaderboard/snapshot-and-rank.md)).

### Percentile

`percentile(snap, karma)` (`karma.rs:160`):

```
100 - (wallets with karma below the user's) * 100 / (users not suspended)
```

- The result is a float, for example `50.0`, as Python's division gives.
- When no user is active the answer is the integer `0`.
- The user's karma is the wallet's, or 0 without a wallet.
- Every wallet row counts in the numerator. The denominator counts users who are not suspended. Both come from the snapshot.

## Roles

Roles change two things, both about the subject or the task, never the caller:

- **Rank groups.** A `Mentor` link is checked before an `Enabler` link. Holding a link of either title takes the user out of the "everyone else" group, even when the link is not verified. Only a verified link places the user on that role's board. `is_active` is not checked, as in Django. The student board (rule 1) has its own eligibility rules, which include a `Student` role link: see [snapshot-and-rank.md](../leaderboard/snapshot-and-rank.md).
- **The intern bucket.** It looks at the roles of the task's **creator** (`task_list.created_by`): an active `Intern` or `Intern Lead` link, verified or not. The subject's own roles play no part in the breakdown.

## Data

| Table | Columns read |
|---|---|
| `karma_activity_log` | `user_id`, `task_id`, `karma`, `appraiser_approved` |
| `task_list` | `event_id`, `ig_id`, `hashtag`, `created_by`, `type_id`, `level_id` |
| `task_type` | `title` |
| `events` | `title`, `event_type` |
| `interest_group` | `name`, `code` |
| `level` | `name` |
| `user_role_link`, `role` | the task creator's `Intern` and `Intern Lead` links |
| `intern_karma_activity_log` | `user_id`, `karma` |

Rank and percentile read only the in-memory snapshot. The snapshot itself is built from `wallet`, the `Mentor` and `Enabler` links in `user_role_link`, the count of active users, and the student board.

Nothing is written.

## Side effects

None.

## Caching and freshness

- The breakdown is read live on every profile view.
- Rank and percentile are up to one snapshot interval old: 60 s by default (`MULEARN_RS_BOARD_REFRESH_SECS`, [ADR 0016](../../adr/0016-sixty-second-freshness.md)). Someone who just earned karma sees the new total at once and the new rank within a minute.

## Changes from Django

The breakdown follows `get_karma_breakdown` (`api/dashboard/profile/profile_serializer.py:73-138`). The rank rules follow `get_karma_rank` (`:166-208`). The percentile follows `get_percentile` (`:287-296`).

- **B1** (`profile_serializer.py:173`, `:289`): fixed. A missing wallet no longer fails the profile. Rank falls back to rule 2 and the percentile uses karma 0.
- **P3** (`profile_serializer.py:166-208`, `:287-296`): Django counted wallets with two or three range scans on every profile view. Rust searches the snapshot.
- Not numbered: equal totals in the breakdown lists come out in a fixed order. Django's grouped query had no `ORDER BY`.
- The percentile denominator was cached for 5 minutes in Django (`profile_serializer.py:141-163`). In Rust it is part of the 60 s snapshot.

## Tests

| Test | File | Pins |
|---|---|---|
| `breakdown_rolls_up_by_bucket` | `karma.rs` (unit) | per-bucket sums, sort order, intern total plus the intern log, the cross-bucket `level` list, empty `events` |
| `rank_rules` | `karma.rs` (unit) | a verified `Mentor` ranked among mentors, an unverified `Mentor` gets `null`, others ranked among others, no wallet gives `null`, percentile `0` with no users |
| doc-test on `percentile` | `karma.rs` | the formula and the float result |
| doc-test on `wallet_key`, `rank_rules` | `karma.rs` | a key from three columns, `None` when one is missing |
| `rank_is_the_profile_rank` | `profile_home.rs` | the learner home shows the profile's rank |
| `public_and_own_profiles_agree` | `profile_read.rs` | an on-board student has a numeric rank, `karma_distribution` and `percentile` are present |
