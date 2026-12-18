# Learner interest groups (`interests.rs`)

The interest groups a user follows as a learner, and the edit that replaces them. The edit also keeps the role links named after interest groups in step with the user's groups.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/ig-edit/` | owner | `interests::list` (`interests.rs:28`) |
| PATCH | `dashboard/profile/ig-edit/` | owner | `interests::edit` (`interests.rs:203`) |

## Behaviour

### GET `ig-edit/`

Answer the interest groups the caller has an **active `LEARNER`** link to, sorted by name, then `id`:

```json
[{"id": "<ig id>", "name": "<ig name>"}]
```

### PATCH `ig-edit/`

The body names the full new list. It replaces every `LEARNER` link. `MENTOR`, `LEAD` and `MODERATOR` links are not touched.

1. Parse the body ([forms.md](../platform/forms.md)). A JSON body that is not an object gives 400 with `response.non_field_errors`.
2. Read `interest_group` (`parse_ids`, `interests.rs:49`). Errors go to `response.interest_group`:

   | Input | Message |
   |---|---|
   | missing | `["This field is required."]` |
   | `null` | `["This field may not be null."]` |
   | not a list | `["Expected a list of items but got type \"<type>\"."]` |
   | an item that is not a UUID | `{"<index>": ["Must be a valid UUID."]}`, one entry per bad item |

   UUIDs are accepted in any case, with or without dashes, and stored in the lower-case dashed form. An empty list is valid and removes every learner group.
3. Check the list (`check_ids`, `interests.rs:73`), in this order. Each failure is `response.interest_group: ["<message>"]`.
   1. At most 3 groups, or 6 when the caller's level has `level_order` 5 or more: `Cannot select more than <n> interest groups`.
   2. No repeats: `Duplicate interest groups are not allowed`.
   3. Every id exists in `interest_group`: `One or more interest groups are invalid`.
4. Replace, in one transaction (`replace`, `interests.rs:121`):
   1. Lock the caller's `user` row (`users::lock`).
   2. Note every group the caller has any link to (all assignment types): the **old** set.
   3. Delete the caller's `LEARNER` links. Insert one active `LEARNER` link per id.
   4. For each id, if the caller has no `user_ig_lvl_link` for that group, insert one at the level whose `level_order` is 1 (lowest `id`). Existing group levels are kept. If no level 1 exists, this step is skipped.
   5. Note every group the caller has any link to again: the **new** set.
   6. Map each set to roles: for each group, the first role (lowest `id`) whose `title` equals the group's `name`. Groups without such a role map to nothing.
   7. Delete the caller's links to roles in the old mapping but not the new one.
   8. For each role in the new mapping that the caller has no link to, insert a link with `verified = 1`, `is_active = 1`, `is_primary = 0`.
5. After commit, bump Django's IG-list cache version (below). A failure is logged at `warn` and the save still succeeds.
6. Queue the webhook message (below).
7. Answer `message.general: ["Interest Group edited successfully"]`.

## Roles

The caller's roles do not decide access. Any active, logged-in user may change their own groups.

The route **writes role links**, to member labels only. A member label is the role Django creates with an interest group: its `title` equals the group's `name`, its description is `<name> Interest Group Member`, it is not an execom role, and it is none of the fixed roles (`Admins`, `Student`, `Mentor` and the rest of `RoleType`). After a save:

- the caller holds a link to the role of every group they are linked to, as a learner or in any other assignment. A new link is verified and active;
- links to the roles of groups they left are deleted;
- a link the caller already had to a kept group's role is left as it was, including its `verified` and `is_active` flags.

Links to any other role are never added or removed (B23).

## Data

| Table | Read | Written |
|---|---|---|
| `user` | row lock | none |
| `user_lvl_link`, `level` | the caller's `level_order` (the limit), the level-1 id | none |
| `interest_group` | existence, `name` | none |
| `user_ig_link` | the caller's links | delete `LEARNER` links; insert (`id`, `user_id`, `ig_id`, `created_by`, `created_at`, `assignment_type = 'LEARNER'`, `is_active = 1`) |
| `user_ig_lvl_link` | the caller's group levels | insert at level 1 for new groups |
| `role` | `id`, `title` | none |
| `user_role_link` | the caller's links to group roles | delete and insert, as above |

## Side effects

| What | Detail |
|---|---|
| Webhook ([webhooks.md](../platform/webhooks.md)) | `user<\|=\|>update<\|=\|><user id>` after every successful save |
| Django's cache | In Django's Redis (database 1), the key `:1:ig:list:version` is incremented **only if it exists**, in one Lua `EVAL`. Django then rebuilds its cached IG lists and member counts. A missing key already makes Django rebuild. Without a configured Redis (`MULEARN_RS_DJANGO_CACHE_REDIS`, or `REDIS_HOST` and `REDIS_PORT`) the step is skipped. |

No files are written.

## Caching and freshness

`GET` is read live. The cache bump above keeps Django's IG lists in step with a save made in Rust. If Redis cannot be reached, Django's cached lists can show old member counts until their TTL runs out.

## Changes from Django

- **B19** (`api/dashboard/profile/profile_view.py:266-295`): made atomic. The link replacement, the group levels and the role links commit together. Django synced the roles after its transaction.
- **B21** (`profile_view.py:237-239`): `GET` is sorted by name, then `id`. Django's query had no `ORDER BY`.
- **B23**: fixed. A security fix; the details are in the confidential blueprint.
- Not numbered: the transaction starts by locking the user row, so simultaneous saves by one user queue. With 16 simultaneous saves by one user, Django answered 500 to 69% of them ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)).
- Not numbered: Django deleted every old group-role link and re-created the ones still needed (`profile_view.py:270-295`). Rust deletes only links to roles the caller no longer qualifies for and keeps the rest unchanged.

Validation order and messages follow `UserIgEditSerializer.validate_interest_group` (`profile_serializer.py:638-658`).

## Tests

| Test | File | Pins |
|---|---|---|
| `interest_groups_are_replaced_in_one_transaction` | `profile_write/interest_groups.rs` | the success message, `GET` order, the `user` webhook, level-1 group levels, duplicate, unknown, non-UUID and too-many errors, a missing field, clearing with `[]` |
| `interest_groups_save_when_the_django_cache_is_down` | `profile_write/interest_groups.rs` | an unreachable Redis does not fail the save |
| `interest_groups_only_touch_member_label_roles` | `profile_write/interest_groups.rs` | B23: a member label is granted and removed with its group; links to other roles stay as they were |
| `parallel_interest_group_saves_all_succeed` | `concurrency.rs` | 12 simultaneous saves all answer 200 and leave one learner link per group |
| `id_list_errors_match_drf` | `interests.rs` (unit) | required, not a list, UUID forms, per-item errors, empty list |
| doc-test on `max_interest_groups` | `users.rs` | 3, or 6 from level 5 |

Parity compares `GET ig-edit/` as a multiset (rule `B21` in `tools/parity.py`).
