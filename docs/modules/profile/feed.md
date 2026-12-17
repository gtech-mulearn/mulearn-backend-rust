# Karma feed (`feed.rs`)

Last month's top user and top college by approved karma, shown on the dashboard home.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/karma-feed/` | public | `feed::karma_feed` (`feed.rs:146`) |

## Behaviour

1. **Pick the month.** Last calendar month in UTC, as a half-open window: from the first day of last month at 00:00 to the first day of this month at 00:00 (`last_month`, `feed.rs:33`).
2. **Serve from the cache** if this month's feed is there (below). Otherwise build it (`build_feed`, `feed.rs:123`), reading three things concurrently:
   - each user's total **approved** karma in the window, with one range scan on `karma_activity_log.created_at`;
   - every distinct (user, College organisation) link;
   - the ids of suspended users.

   The ranking is done in memory. Grouping the month in SQL made MySQL walk the whole log in `user_id` order (8–28 s on 50,000 users), past the statement timeout (`feed.rs:9-11`).
3. **Top user** (`leaders`, `feed.rs:67`): the highest total; on a tie, the lowest user id. Suspended users are skipped. Then read the winner's `full_name` and `muid`.
4. **Top college:** for each College, the sum of the totals of its linked users; on a tie, the lowest college id. Each (user, college) link counts once. A user linked to two colleges counts for both. Suspended users still count for their college. Users without a College link and colleges with no karma are left out.
5. **Answer:**

```json
{"top_user": {"karma": 1200, "full_name": "…", "muid": "…@mulearn"}, "top_college": {"karma": 9800, "name": "<college title>"}}
```

With no approved karma in the window: `{"top_user": {"karma": 0, "full_name": null, "muid": null}, "top_college": {"karma": 0, "name": null}}`.

## Roles

Roles play no part. Only `org_type = 'College'` organisation links count for the college side; that is an organisation type, not a role.

## Data

| Table | Columns read |
|---|---|
| `karma_activity_log` | `user_id`, `karma`, `appraiser_approved`, `created_at` |
| `user_organization_link`, `organization` | `user_id`, `org.id`, `org.title`, `org_type` |
| `user` | `suspended_at`, `suspended_by`; the winner's `full_name`, `muid` |

Nothing is written.

## Side effects

None.

## Caching and freshness

- The serialized answer is cached in process memory per month key (`YYYY-MM` of the window), for **1 hour** (`ProfileState::karma_feed`, up to 4 entries).
- Concurrent misses build it once. The others wait for that build.
- A new month uses a new key, so the feed switches over at the first request after midnight UTC on the 1st.
- Approvals of last month's logs that land later show within the hour ([ADR 0016](../../adr/0016-sixty-second-freshness.md)).
- A failed build answers 500 and is not cached.

## Changes from Django

- **B4** (`api/dashboard/profile/profile_view.py:842`, `:875-901`): fixed. The top college counts College organisations only, each (user, college) link once, over a UTC month window. This is the monthly college board's rule.
- Not numbered: suspended users cannot be the top user. Django's top-user query did not check suspension (`profile_view.py:854-866`). The soft delete in [ADR 0012](../../adr/0012-account-deletion-is-soft-delete.md) needs this check.
- Not numbered: ties end on the lowest id. Django's queries had no tie-break.
- Not numbered: Django cached the feed in Redis per local calendar day, until local midnight (`profile_view.py:844`, `:907-913`). Rust caches it in memory per month for an hour.

## Tests

| Test | File | Pins |
|---|---|---|
| `karma_feed_is_cached_per_month` | `profile_read.rs` | the answer is an object, and a second call returns the same bytes |
| `last_month_crosses_years` | `feed.rs` (unit) | the window across a year boundary and at month end |
| `empty_month_has_no_leaders` | `feed.rs` (unit) | no totals, no leaders |
| `ties_go_to_the_lowest_id` | `feed.rs` (unit) | user and college tie-breaks |
| `suspended_users_cannot_top_but_still_count_for_their_college` | `feed.rs` (unit) | the suspension rule on both sides |
| `users_without_a_college_and_colleges_without_karma_are_ignored` | `feed.rs` (unit) | the college side's inputs |
| doc-tests on `last_month` and `leaders` | `feed.rs` | the window and a multi-college user |

Parity rule `B4` in `tools/parity.py` recomputes the top college in SQL to explain the difference from Django.
