# Levels (`levels.rs`)

The level ladder with each level's tasks, marked as completed or not for one user, and the caller's progress on their current level.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/get-user-levels/` | owner | `levels::own` (`levels.rs:207`) |
| GET | `dashboard/profile/get-user-levels/{muid}/` | public profile | `levels::public` (`levels.rs:212`) |
| GET | `dashboard/profile/user-level-feed/` | owner | `levels::feed` (`levels.rs:218`) |

## Behaviour

### GET `get-user-levels/` and `get-user-levels/{muid}/`

1. Find the user.
   - Own route: the caller.
   - Public route: `users::public_user_id`. Unknown or suspended muid: 400 `Invalid muid`. No settings row, or `is_public` not true: 400 `Private Profile`.
2. Load three things concurrently (`render`, `levels.rs:173`):
   - **The catalogue** (`Catalogue::load`, `levels.rs:79`), shared by all users and cached: every level by `level_order` (then `id`), and every task that has a `level_id`, with its interest group's name and its submission channel, by task `id`.
   - The ids of tasks the user has an **approved** log for.
   - The names of every interest group the user has a link to, whatever its `assignment_type` or `is_active`.
3. Build one entry per level (`levels_for`, `levels.rs:141`):
   - For levels with `level_order` 1 to 4, every task of the level is a candidate.
   - From `level_order` 5 on, only tasks of an interest group the user is in.
   - A deleted task (`is_deleted`) is never listed, even when the user completed it. Any other candidate is listed when the user completed it or when it is `active`.
4. Answer the list:

```json
[{
  "name": "<level name>",
  "tasks": [{
    "task_name": "…", "discord_link": "…", "hashtag": "#…", "active": true, "completed": false,
    "karma": 20, "task_description": "…",
    "interest_group": {"id": "…", "name": "…"},
    "submission_channel": {"id": "…", "name": "…", "discord_id": "…"}
  }],
  "karma": 0
}]
```

`karma` on a task can be `null` (variable-karma tasks). `karma` on a level is the karma the level needs. Missing interest groups and channels give `null` ids and names.

### GET `user-level-feed/`

1. Find the caller's newest level link (`user_lvl_link`, by `created_at` then `id`, descending).
2. None: answer `{"level_order": 0, "level_name": "", "level_karma": 0, "user_karma": 0}`.
3. Otherwise sum the caller's approved karma on tasks of that level, and answer:

```json
{"level_order": 2, "level_name": "<name>", "level_karma": 60, "user_karma": 45}
```

## Roles

Roles play no part. The level-5-and-up filter uses the user's interest-group links (`user_ig_link`), not role links. A `MENTOR`, `LEAD` or `MODERATOR` link to a group counts the same as a `LEARNER` link here, as in Django.

## Data

| Table | Columns read |
|---|---|
| `level` | `id`, `name`, `karma`, `level_order` |
| `task_list` | `id`, `level_id`, `title`, `discord_link`, `hashtag`, `active`, `is_deleted`, `karma`, `description`, `ig_id`, `channel_id` |
| `interest_group` | `name` |
| `channel` | `name`, `discord_id` |
| `karma_activity_log` | `task_id`, `karma`, `appraiser_approved` |
| `user_ig_link` | the user's groups |
| `user_lvl_link` | the caller's current level (feed only) |
| `user`, `user_settings` | the public-profile check |

Nothing is written.

## Side effects

None.

## Caching and freshness

- The catalogue is cached in memory for **60 s** (`ProfileState::catalogue`, one entry). Concurrent misses load it once. A new, deactivated or deleted task shows within a minute ([ADR 0016](../../adr/0016-sixty-second-freshness.md)).
- Completed tasks, the user's groups and the level feed are read live on each request.
- A failure to load the catalogue answers 500.

## Changes from Django

- **B2** (`api/dashboard/profile/profile_view.py:539-541`): fixed. A user with no settings row is private. Django answered 500.
- Not numbered: a deleted task is not listed. Django listed it (`profile_serializer.py:485` at 61d7c949) until dev beb30fd0 added `is_deleted=False` to the query (`profile_serializer.py:445`); since then both agree, also for a deleted task the user completed.
- Not numbered: levels with the same `level_order` end on `id`. Django ordered by `level_order` only (`profile_view.py:551`).
- Django loaded the tasks on every request (`profile_serializer.py:443-452`). Rust shares one catalogue per process.

`user-level-feed/` matches `UserLevelFeedAPI` (`profile_view.py:919-962`), including the zero answer for a user with no level.

## Tests

| Test | File | Pins |
|---|---|---|
| `logs_levels_socials_and_badges` | `profile_read.rs` | own and public lists agree and are not empty; the feed has `level_order` ≥ 1 for a user with a level and `0` for one without |
| `filters_by_state_and_interest_group` | `levels.rs` (unit) | an open task and a closed but completed task are listed; a deleted task is not, even when completed; the level-5 interest-group filter |

Parity rule `B2` in `tools/parity.py` explains the expected difference from Django.
