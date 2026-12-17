# Wadhwani boards (`wadhwani.rs`)

Two boards for the Wadhwani programme: the top 12 colleges and the top 20 zones by approved karma on eight programme tasks. Each is one SQL query, cached for 15 minutes.

## Routes

| Method | Path | Who may call |
|---|---|---|
| GET | `leaderboard/wadhwani-college/` | public |
| GET | `leaderboard/wadhwani-zonal/` | public |

No parameters. The query string is ignored.

## Behaviour

1. Look up the cache entry (`college` or `zonal`). On a hit, return the stored bytes (`lib.rs:143`).
2. On a miss, one request runs the query; other requests for the same key wait for it.
3. An award counts when all of these hold (`wadhwani.rs:23`):
   - it is a `karma_activity_log` row with `appraiser_approved = 1`;
   - its task's `task_list.hashtag` is one of the eight programme hashtags: `#lp24-interpersonalskills`, `#lp24-professional`, `#lp24-obtainanappropriatejob`, `#ge-speaking-listening`, `#ge-problemsolving`, `#cl-entrp-customer`, `#cl-entrp-mindset`, `#cl-entrp-intro`;
   - its user is in the Discord guild (`user.exist_in_guild = 1`) and has a `user_role_link` to the role titled `Student`;
   - its user has a `user_organization_link` to an organization with `org_type = 'College'`. Duplicate link rows for one user and one College count once.

   There is no date window: all approved programme awards count.
4. **Colleges** (`wadhwani.rs:67`): per College, `total_karma` is the sum of counted awards and `students` the number of distinct students with one. Order: `total_karma` desc, then `organization.id` asc. Top 12.
5. **Zones** (`wadhwani.rs:79`): each College is placed in its zone through `organization.district_id` → `district.zone_id` → `zone.name`. Rows are grouped by zone name. Colleges with no district or zone form one group with `zone_name: null`. `students` counts distinct students across the zone. Order: `total_karma` desc, then `zone_name` asc (MySQL sorts `null` first). Top 20.
6. Serialize the envelope once and store the bytes for 15 minutes.

## Response shapes

The `response` value of the envelope.

`wadhwani-college/`:

```json
[{"code": "EXC", "title": "Example College of Engineering", "total_karma": 3400, "students": 41}]
```

`wadhwani-zonal/`:

```json
[{"zone_name": "North Zone", "total_karma": 9100, "students": 120},
 {"zone_name": null, "total_karma": 300, "students": 4}]
```

No awards gives `[]`.

## Roles

- **Caller:** roles play no part. The routes are public and read no token.
- **Subject:** an award counts only if its user has a `Student` role link, in any state (verified or not). Other roles do not matter. A user's suspension is not checked, as in Django.

The role catalogue is in [roles/](../../roles/README.md).

## Data

Read only.

| Table | Columns |
|---|---|
| `organization` | `id`, `code`, `title`, `org_type`, `district_id` |
| `user_organization_link` | `org_id`, `user_id` |
| `user` | `id`, `exist_in_guild` |
| `user_role_link`, `role` | `user_id`, `role_id`; `id`, `title` |
| `karma_activity_log` | `user_id`, `task_id`, `karma`, `appraiser_approved` |
| `task_list` | `id`, `hashtag` |
| `district` | `id`, `zone_id` (zonal board) |
| `zone` | `id`, `name` (zonal board) |

## Caching and freshness

- A moka cache in `LeaderboardState` (`lib.rs:78`): two keys, time to live 15 minutes, per process. Django used the same 15 minutes (`api/leaderboard/leaderboard_view.py:29`), in Redis.
- Concurrent misses run one query (single flight).
- A failed query is not cached. That request gets a 500 and the next one tries again.
- These boards are not in the 60 s snapshot. The 15-minute bound was kept ([ADR 0016](../../adr/0016-sixty-second-freshness.md)).

## Changes from Django

| # | Django on `dev` | Rust |
|---|---|---|
| B17 | `api/leaderboard/leaderboard_view.py:248` (colleges) and `:314` (zones): the `Sum` runs over the joined link rows, so a student with two link rows to one College had each award added twice. | Each approved award counts once per College. |
| B6 | `leaderboard_view.py:260` and `:329` order by `total_karma` only, so ties had no fixed order. | Ordering made deterministic: ties end on the College id or the zone name. |

Unchanged: the eight hashtags, the approval, guild and `Student` conditions, the limits of 12 and 20, field names and key order, and the 15-minute cache.

## Tests

- `crates/server/tests/api/leaderboard.rs::wadhwani_boards_are_cached`: both routes return a list, and a second call returns the same bytes.
- Parity (`tools/parity.py`): each seed requests both boards from Django and Rust. No INTENDED rule covers them, so any difference would be a regression. In the recorded run (`bench/results/parity.json`, 5 seeds) all ten requests matched.
