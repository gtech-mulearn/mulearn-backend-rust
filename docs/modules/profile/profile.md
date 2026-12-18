# Profile view (`profile.rs`, `users.rs`)

The profile page: identity, roles, organisations, karma, rank, level, pictures and interest groups of one user. The same answer serves the caller's own profile and any public profile by muid.

`users.rs` holds the lookups that every profile route shares. It is described at the end of **Behaviour**.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/user-profile/` | owner | `profile::own` (`profile.rs:118`) |
| GET | `dashboard/profile/user-profile/{muid}/` | public profile: anyone, for a user whose profile is public | `profile::public` (`profile.rs:128`) |

## Behaviour

1. **Load the subject** with one query (`CORE`, `profile.rs:41`): the `user` row joined with `wallet`, `user_lvl_link` and its `level`, and `user_settings`. Suspended users are never found.
   - Own route: the caller's row. Not found: 400 `Invalid muid`.
   - Public route: the row with that muid. Unknown or suspended: 400 `Invalid muid`. `is_public` not true, or no settings row: 400 `Private Profile`.
2. **Load the rest concurrently** (`render`, `profile.rs:199`): role links, College and Company links, interest groups, the karma breakdown, the leaderboard snapshot, and the two picture URLs.
3. **Answer**, in Django's key order:

| Key | Value |
|---|---|
| `id`, `full_name`, `gender`, `muid` | `user` columns |
| `joined` | `user.created_at` as DRF prints it: `2026-01-05T10:20:30Z` (microseconds only when not zero) |
| `roles` | Titles of every role link, without repeats, in link order (`created_at`, then `id`) |
| `role_verification` | One `{"role", "is_verified"}` per role link, same order |
| `lead_enabler_verified` | `true` when a `Lead Enabler` link is verified and active |
| `college_id`, `college_code` | The newest College link (`created_at` then `id`, descending), or `null` |
| `company_id`, `company_name` | The newest Company link, or `null` |
| `org_district_id` | The college's `district_id`, else the company's, else `null` |
| `karma` | `wallet.karma`, or `null` when there is no wallet |
| `rank` | See [karma.md](karma.md#rank). A number or `null`. |
| `karma_distribution` | See [karma.md](karma.md#breakdown) |
| `level`, `grit` | The level name and `grit` from the user's level link, or `null` |
| `profile_pic`, `cover_pic` | The picture URL when the file exists, else `null` ([media.md](../platform/media.md)) |
| `interest_groups` | See below |
| `max_interest_groups` | `3`, or `6` when the user's level has `level_order` 5 or more |
| `is_public` | `user_settings.is_public`, or `null` without a settings row |
| `percentile` | See [karma.md](karma.md#percentile) |

`interest_groups` lists the user's `user_ig_lvl_link` rows whose group is one of the user's **active `LEARNER`** links in `user_ig_link`, oldest first (`created_at`, then `id`). Each entry:

```json
{"id": "<ig id>", "name": "<ig name>", "karma": 120, "selected": true, "level": {"count": 2, "unit": "level"}}
```

`karma` is the user's approved karma on tasks of that group. `count` is the `level_order` of the group level.

For a public profile, the own and public answers are identical.

### Shared lookups (`users.rs`)

| Item | What it does |
|---|---|
| `ACTIVE` | The `WHERE` fragment `suspended_at IS NULL AND suspended_by IS NULL`. Every lookup hides suspended users, as Django's `User.objects` does. |
| `lock(tx, user_id)` (`:18`) | `SELECT id FROM user WHERE id = ? FOR UPDATE`. Every multi-row profile write calls it first ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)). |
| `public_user_id(pool, muid)` (`:32`) | The public-profile check used by `user-log/{muid}/`, `get-user-levels/{muid}/` and `socials/{muid}/`: 400 `Invalid muid` for an unknown or suspended muid, 400 `Private Profile` when the first settings row (lowest `id`) is missing or not public. |
| `invalid_muid()` | The 400 `Invalid muid` error. |
| `role_links(pool, user_id)` (`:61`) | Every role link of a user, verified or not, active or not, with `role.title`, oldest first. |
| `level_order(pool, user_id)` (`:74`) | The `level_order` of the user's first level link (lowest `id`). |
| `max_interest_groups(level_order)` (`:93`) | 3, or 6 from level 5. Used by the profile and by `PATCH ig-edit/`. |

## Roles

Roles do not decide who may call. They change what the answer shows about the **subject** (the profile's owner). The caller's roles never matter.

| Field | Which links count |
|---|---|
| `roles` | Every `user_role_link` of the subject: verified or not, active or not. |
| `role_verification` | The same links, each with its `verified` flag. Clients use it to tell verified roles apart. |
| `lead_enabler_verified` | Only a `Lead Enabler` link that is both verified and active. |
| `rank` | The all-time student board first. Otherwise a `Mentor` link (then an `Enabler` link) puts the subject in that peer group, and only a verified link gives a rank. Everyone else is ranked among users with neither link. Details in [karma.md](karma.md#rank). |
| `college_*`, `company_*` | Organisation links, not roles. A person with both a College and a Company link (for example a `Student` who is also a `Mentor`) shows both. |

Role titles are `role.title` values from the database, for example `Student`, `Mentor`, `Enabler`, `Lead Enabler`. Users often hold several at once. See [roles/](../../roles/README.md).

## Data

| Table | Columns read |
|---|---|
| `user` | `id`, `full_name`, `gender`, `muid`, `created_at`, `suspended_at`, `suspended_by` |
| `wallet` | `karma`, `updated_at`, `created_at` (the last two order the peer rank) |
| `user_lvl_link`, `level` | `grit`, `level.name`, `level.level_order` |
| `user_settings` | `is_public` |
| `user_role_link`, `role` | `verified`, `is_active`, `created_at`, `role.title` |
| `user_organization_link`, `organization` | College and Company links: `org.id`, `code`, `title`, `org_type`, `district_id` |
| `user_ig_link` | active `LEARNER` links |
| `user_ig_lvl_link`, `interest_group`, `level` | the group levels |
| `karma_activity_log`, `task_list` | approved karma per interest group |

The karma breakdown reads more tables: see [karma.md](karma.md#data). Nothing is written.

## Side effects

None. Two picture files are checked for existence on disk, in one blocking task.

## Caching and freshness

- `rank` and `percentile` come from the leaderboard snapshot, rebuilt every 60 s. They can be up to one interval old ([ADR 0016](../../adr/0016-sixty-second-freshness.md), [snapshot-and-rank.md](../leaderboard/snapshot-and-rank.md)).
- Everything else is read live, including `karma`, so the karma total is always current.
- Pictures are checked on each request. A new cover shows at once.

## Changes from Django

- **B1** (`api/dashboard/profile/profile_serializer.py:173`, `:289`): fixed. A user without a wallet gets `karma: null`, a rank only if they are on the student board, and a percentile computed with karma 0. Django answered 500.
- **B3** (`profile_view.py:346`): fixed. An unknown or suspended muid gives 400 `Invalid muid`, like the sibling routes. Django answered 500.
- **B21** (`profile_serializer.py:370-374`): `interest_groups` is sorted by link `created_at`, then `id`. Django's query had no `ORDER BY`.
- **P3** (`profile_serializer.py:166-208`, `:287-296`): rank and percentile are binary searches over the snapshot. Django counted wallets on every view.
- Not numbered: `roles` keeps link order. Django built it from a Python set, so its order could differ between processes (`profile_serializer.py:304`). Parity compares `roles` sorted.
- Not numbered: `role_verification` is in link order. Django read the links without an `ORDER BY` (`profile_serializer.py:309-317`), so it got index order. Parity compares the list as a multiset.
- `users::public_user_id` fixes B2 on the three routes that use it: see [activity.md](activity.md), [levels.md](levels.md), [socials.md](socials.md). `user-profile/{muid}/` already treated a missing settings row as private in Django (`profile_view.py:351-352`).

## Tests

| Test | File | Pins |
|---|---|---|
| `public_and_own_profiles_agree` | `profile_read.rs` | an on-board student has a rank and a college, `Student` in `roles`, picture URLs, own equals public, `Private Profile`, `Invalid muid` for unknown and suspended muids |
| `tokens_are_checked_like_django` | `profile_read.rs` | every token rejection on `user-profile/` answers 403 with `statusCode: 1000` |
| `sharing_toggles_the_public_profile` | `profile_write/account.rs` | the public route follows the privacy switch |
| `titles_keep_first_seen_order` | `profile.rs` (unit) | `roles` order and de-duplication |
| doc-test on `max_interest_groups` | `users.rs` | 3 or 6 |

Parity rules `B1`, `B3` and `B21` in `tools/parity.py` explain the expected differences from Django.
