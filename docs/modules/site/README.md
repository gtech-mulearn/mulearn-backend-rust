# Site: public site reads (`crates/site`)

The site module serves the reads behind the public μLearn website and the mobile app's start-up check. Every route is public.

## Routes

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `app/version/` | public | `mobile_app/views.py::AppVersionAPI` | `{android: {min_version, latest_version, store_url}, ios: {...}}` |
| GET | `public/global-count/` | public | `common_views.py::GlobalCountAPI` | landing page counters, below |
| GET | `public/list-ig/` | public | `ListIGAPI` | `[{name}]` of the active interest groups |
| GET | `public/list/levels/` | public | `ListAllLevelInfo` | `[{name, tasks}]`, every level with its open tasks |
| GET | `public/profile-pic/{muid}/` | public | `UserProfilePicAPI` | `{image}`: the picture URL, or `null` |

## Behaviour

### `app/version/`

Reads the six `system_setting` rows `app_{android,ios}_{min_version,latest_version,store_url}` by primary key. A missing row is `""`. Keys match exactly: the column's collation would also return `APP_IOS_STORE_URL`, which Django's dictionary lookup does not use, and neither does Rust. Read on every request, so an Admin's change shows at once.

### `public/global-count/`

| Key | Value |
|---|---|
| `members` | every user |
| `org_type_counts` | `[{org_type, org_count}]` for College, Company and Community, by `org_type` |
| `enablers_mentors_count` | `[{role__title, role_count}]`: Mentor and Enabler role links, verified or not, by title |
| `ig_count` | every interest group |
| `learning_circle_count` | every learning circle |

The five counts run at the same time.

### `public/list-ig/`

The names of groups with `status = 'active'`, by name, then `id`.

### `public/list/levels/`

Levels by `level_order`, then `id`. Each has `name` and `tasks`; a task is listed when it has a level, is open (`active`) and is not deleted. Tasks within a level are ordered by `id`. Each task is:

```json
{"task_name": "...", "discord_link": "...", "hashtag": "#...", "active": true, "completed": false,
 "karma": 50, "task_description": "...",
 "interest_group": {"id": "...", "name": "..."},
 "submission_channel": {"id": "...", "name": "...", "discord_id": "..."}}
```

A task with no group or channel has `null` in each of that object's fields. `completed` is always `false`.

### `public/profile-pic/{muid}/`

Finds the user by μID (the first by id, as Django's `.first()`). An unknown μID is 400 `User not found`. The answer is the profile picture URL when the file exists, otherwise `null`. The picture is shown for private profiles too ([ADR 0033](../../adr/0033-private-profiles-on-public-reads.md)).

## Roles

None of these routes checks a role. `global-count` counts Mentor and Enabler role links, verified or not, as Django does.

## Data

Reads `system_setting`, `user`, `organization`, `user_role_link`, `role`, `interest_group`, `learning_circle`, `level`, `task_list` and `channel`, and the media directory. Writes nothing.

## Caching and freshness

| Route | Cache |
|---|---|
| `app/version/` | none |
| `public/global-count/` | 5 minutes, all five counts built together, one build at a time (Django's `CACHE_TTL`). Django also refreshes parts of its copy when its models are saved; Rust's copy can lag by up to 5 minutes |
| `public/list-ig/` | none |
| `public/list/levels/` | 60 s, the same catalogue the profile's `get-user-levels/` uses ([ADR 0016](../../adr/0016-sixty-second-freshness.md)) |
| `public/profile-pic/{muid}/` | none |

## Changes from Django

| Bug | Change |
|---|---|
| W1-B36 | `list/levels/` no longer lists deleted tasks still marked open, and orders tasks by `id` |
| W1-B37 | `list-ig/` and the two `global-count` lists have an order |

## Tests

`crates/server/tests/api/site_reads.rs`: app version keys and case, counts against SQL and the cache, active IG names, levels against SQL (W1-B36), pictures present, absent and unknown μID.
