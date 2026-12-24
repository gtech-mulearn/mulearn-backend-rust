# Learner home (`home/mod.rs`, `home/summary.rs`, `home/streak.rs`)

The numbers on the learner's home screen in the dashboard and the app: karma this week, total karma, rank, circles, streak, the next circle meeting and the job count. Ported from Django's `api/dashboard/home/views.py` (wave 3).

## Routes

| Method | Path | Access | Django view |
|---|---|---|---|
| GET | `dashboard/home/learner/summary/` | login | `LearnerDashboardSummaryAPIView` |
| GET | `dashboard/home/learner/streak/` | login | `LearnerStreakAPIView` |

Both show the caller's own data only; the user comes from the token. Other methods answer 405, as Django's.

## Behaviour

### `learner/summary/`

`message.general` is `["Learner dashboard summary fetched successfully"]`. The answer, in Django's key order:

```json
{
  "stats": {"weekly_karma": 11, "total_karma": 240, "rank": 17, "active_circles": 1, "streak_days": 3},
  "next_meeting": {"id": "…", "circle_id": "…", "circle_name": "…", "title": "…",
                   "starts_at": "2026-12-27T10:00:00+00:00", "duration_minutes": 45,
                   "meeting_link": "https://…", "rsvp_status": "joined"},
  "quick_action_counts": {"circles": 1, "leaderboard_rank": 17, "job_openings": 13}
}
```

| Key | Value |
|---|---|
| `weekly_karma` | the karma of the caller's approved logs (`appraiser_approved = 1`) created in the last 7 days (from now, not from midnight) |
| `total_karma` | the wallet's karma; 0 without a wallet |
| `rank`, `leaderboard_rank` | the profile rank ([karma.md](karma.md#rank)); `null` where the profile shows none |
| `active_circles`, `circles` | the caller's accepted circle links |
| `streak_days` | as `learner/streak/` |
| `next_meeting` | the first meeting from now on of a circle the caller has accepted, earliest first, then by id; `null` when there is none. `starts_at` is Python's `isoformat()` with `+00:00`; `rsvp_status` is always `joined` |
| `job_openings` | the postings `public/jobs/` lists ([site](../site/README.md#publicjobs)): Active, not deleted, of a verified company, not past `expires_at` |

The caller's wallet, weekly karma and circle count are one query. It runs at the same time as the role links, the counted days, the next meeting and the job count; the rank is a binary search over the leaderboard snapshot. Five queries in all, concurrently; Django ran eight, one after another.

### `learner/streak/`

`message.general` is `["Learner streak fetched successfully"]`; the answer is `{streak_days, last_activity_at, activity_dates}`.

- A day counts when the caller has an approved karma log created on it. Days are UTC dates ([ADR 0026](../../adr/0026-days-and-months-stay-utc.md)).
- `activity_dates` are the 30 newest counted days, newest first, as `YYYY-MM-DD`. `last_activity_at` is the first of them, or `null`. Both are plain dates despite the `_at` name, as Django's.
- `streak_days` is the run of consecutive counted days that ends today or yesterday, and 0 when the newest counted day is older. Only the 30 days read count, so the streak shows at most 30, as Django's. A day after today (a clock ahead of the server's) is skipped.

### An account gone meanwhile

The token check caches the account state for 60 s. An account suspended or erased inside that window gets Django's answer on both routes: 401, `statusCode` 401, `message: {"general": ["User not found"], "error_code": "USER_NOT_FOUND"}`, `response: {}`.

## Roles

No role is checked. Roles change the rank only, by the profile's rules: a `Mentor` or `Enabler` link moves the caller to that role's board ([karma.md](karma.md#roles)).

## Data

| Table | Read for |
|---|---|
| `user`, `wallet` | the account (active only) and its karma |
| `karma_activity_log` | weekly karma and counted days, through `idx_karma_activity_log_user_karma` |
| `user_circle_link`, `circle_meeting_log`, `learning_circle` | circles and the next meeting |
| `user_role_link`, `role` | the rank group |
| `company_jobs`, `company` | the job count |

Nothing is written.

## Caching and freshness

The rank comes from the leaderboard snapshot and can be up to one refresh interval old (60 s, [ADR 0016](../../adr/0016-sixty-second-freshness.md)). Everything else is read live.

## Changes from Django

| Number | Change |
|---|---|
| W3-ENH-11 | The streak ends today or yesterday and counts approved days only; `activity_dates` lists approved days only. Django counted back from the newest day however old, over every log. `weekly_karma` sums approved logs only, as the profile does; pending logs carry 0, so only rejected logs that kept karma change it. |
| W3-ENH-12 | `rank` and `leaderboard_rank` are the profile rank. Django counted every wallet with more karma, suspended users and other roles included, so one person saw two ranks. |
| W3-ENH-13 | `job_openings` counts the postings `public/jobs/` lists. Django also counted postings of unverified companies and postings past `expires_at`. |
| Not numbered | `next_meeting` breaks equal start times by id; Django's query had no tie-break. |

## Tests

| Test | File | Pins |
|---|---|---|
| `summary_and_streak_of_a_learner` | `profile_home.rs` | exact bodies for a throwaway learner: approved, pending and rejected logs, the 7-day window, UTC midnight edges, a gap, a run ending yesterday, a lapsed run, accepted and unaccepted circles, past, later and unaccepted meetings, the job count against SQL |
| `rank_is_the_profile_rank` | `profile_home.rs` | an on-board student and a verified Mentor: the same rank and karma as `user-profile/` |
| `an_account_gone_meanwhile_is_401` | `profile_home.rs` | the exact 401 body on both routes |
| `both_need_a_login` | `profile_home.rs` | 403 with `statusCode` 1000 without a token |
| `matches_the_plain_rule`, `never_longer_than_the_days_read` | `home/streak.rs` (property) | the streak rule over random day sets and days |
| `today_and_yesterday_edges`, `days_after_today_are_skipped`, `month_and_year_boundaries_are_consecutive_days`, `the_answer_lists_what_was_read` | `home/streak.rs` (unit) | the edges |
| `parts_go_where_django_put_them`, `no_wallet_no_rank_no_meeting` | `home/summary.rs` (unit) | key order and the `null`s |

Hand mutants: `w3_home.py` (local tool).
