# Karma log and badges (`activity.rs`)

A user's approved karma log, and the badges for the three TFP 2.0 tasks.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/user-log/` | owner | `activity::own_log` (`activity.rs:47`) |
| GET | `dashboard/profile/user-log/{muid}/` | public profile | `activity::public_log` (`activity.rs:52`) |
| GET | `dashboard/profile/badges/{muid}` | public: anyone, for any active user. There is no trailing slash, as in Django. | `activity::badges` (`activity.rs:60`) |

`badges/{muid}` does not check `is_public`, as in Django. It answers only the user's full name and up to three task titles.

## Behaviour

### GET `user-log/` and `user-log/{muid}/`

1. Find the user.
   - Own route: the caller.
   - Public route: `users::public_user_id`. Unknown or suspended muid: 400 `Invalid muid`. No settings row, or `is_public` not true: 400 `Private Profile`.
2. Read every **approved** log of the user (`appraiser_approved = 1`) with its task title, newest first (`created_at`, then `id`, both descending).
3. Answer the whole list. There is no paging.

```json
[{"task_name": "<task title>", "karma": 20, "created_date": "2026-01-05 10:20:30+00:00"}]
```

`created_date` is Python's `str()` of the timestamp: a space between date and time, `+00:00`, and microseconds only when they are not zero.

### GET `badges/{muid}`

1. Find the active user with that muid. Unknown or suspended: 400 with `response: "The given muid seems to be invalid"` (a string, with an empty `message.general`).
2. Read the user's **approved** logs on tasks whose hashtag is one of `#tfp2.0-scratch`, `#tfp2.0-command-line`, `#tfp2.0-git-github`, lowest log `id` first.
3. For each hashtag, in that order, take the task title of its first log.
4. Answer `{"full_name": "<name>", "completed_tasks": ["<title>", …]}`. A user with none of the three gets an empty list.

## Roles

Roles play no part. The routes read karma logs and task titles only.

## Data

| Table | Columns read |
|---|---|
| `user` | `id`, `muid`, `full_name`, `suspended_at`, `suspended_by` |
| `user_settings` | `is_public` (public `user-log` only) |
| `karma_activity_log` | `user_id`, `task_id`, `karma`, `created_at`, `appraiser_approved` |
| `task_list` | `title`, `hashtag` |

Nothing is written.

## Side effects

None.

## Caching and freshness

None. Every request reads the database, so a log approved a moment ago shows at once.

## Changes from Django

- **B2** (`api/dashboard/profile/profile_view.py:380-382`): fixed. A user with no settings row is private. Django answered 500.
- **B16** (`profile_view.py:729-733`): fixed. Only approved logs count as completed badges.
- Not numbered: logs with the same `created_at` end on `id`. Django ordered by `created_at` only (`profile_view.py:398`).

Unknown and suspended muids give the same 400 `Invalid muid` as in Django (`profile_view.py:373-378`).

## Tests

| Test | File | Pins |
|---|---|---|
| `logs_levels_socials_and_badges` | `profile_read.rs` | key order `task_name`, `karma`, `created_date`; own and public logs agree; `completed_tasks` is a list; the 400 text for an unknown muid |
| `public_and_own_profiles_agree` | `profile_read.rs` | `Private Profile` and `Invalid muid` on the sibling profile route, which uses the same rules |

Parity rules `B2` and `B16` in `tools/parity.py` explain the expected differences from Django.
