# Social links (`socials.rs`)

A user's links to nine external accounts. Adding the first link to an account awards 20 karma. Clearing it takes the karma back.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/socials/` | owner | `socials::own` (`socials.rs:94`) |
| GET | `dashboard/profile/socials/{muid}/` | public profile | `socials::public` (`socials.rs:99`) |
| PUT | `dashboard/profile/socials/edit/` | owner | `socials::edit` (`socials.rs:174`) |

## Behaviour

The nine accounts, in Django's field order, with their length limits (`ACCOUNTS`, `socials.rs:23`):

| Field | Max characters |
|---|---|
| `github`, `facebook`, `instagram` | 60 |
| `linkedin` | 255 |
| `dribble`, `behance`, `stackoverflow`, `medium`, `hackerrank` | 60 |

`dribble` is spelled as the database column is.

### GET `socials/` and `socials/{muid}/`

1. Find the user.
   - Own route: the caller.
   - Public route: `users::public_user_id`. Unknown or suspended muid: 400 `Invalid muid`. No settings row, or `is_public` not true: 400 `Private Profile`.
2. Read the user's first `socials` row (lowest `id`).
3. Answer the nine fields in order:
   - with a row: each column's value, or `null`;
   - without a row: `""` for every field (DRF's initial value).

### PUT `socials/edit/`

1. Parse the body ([forms.md](../platform/forms.md)). A JSON body that is not an object gives 400 with `response.non_field_errors`.
2. Validate only the account fields that were sent. Unknown fields are ignored. Each value is optional text: `null` and blank are allowed, and it is trimmed. Errors go to `response`, per field: `Not a valid string.`, `Ensure this field has no more than 60 characters.` (`255` for `linkedin`), `Null characters are not allowed.`.
3. In one transaction:
   1. Lock the caller's `user` row (`users::lock`), then the caller's `socials` row (`FOR UPDATE`).
   2. If the caller has no `socials` row, insert an empty one. This happens even when no account field was sent, as in Django.
   3. For each sent field, compare the old and the new value. `null` and `""` both count as blank.

      | Old | New | Karma |
      |---|---|---|
      | blank | filled | award +20 |
      | filled | blank | take back −20 |
      | filled | a different value | none |
      | blank | blank, or unchanged | none |

      - Both go through the shared karma helper ([tasks](../tasks/README.md#karma-awards-karmars)), with 20 karma and the caller as approver.
      - **Award:** find the live task with hashtag `#social_<field>` (lowest `id`). If there is none, or the caller already holds its award, nothing happens. Otherwise insert a `karma_activity_log` row for the caller: 20 karma, peer and appraiser approved by the caller, `mentor_review_status = 'PENDING'`. Then add 20 to the caller's `wallet.karma`, creating the wallet if it is missing.
      - **Take back:** delete the caller's logs of that task and subtract their karma from the wallet. If there is none, nothing happens.
   4. Update the sent columns and `updated_at`.
4. After commit, queue one webhook message per new award log (below).
5. Answer `message.general: ["Socials Updated"]`.

## Roles

Roles play no part. Any active, logged-in user may edit their own links and earn the award. Public reads follow the profile's `is_public` switch only.

## Data

| Table | Read | Written |
|---|---|---|
| `user` | the public-profile check, the row lock | none |
| `user_settings` | `is_public` (public route) | none |
| `socials` | the nine columns | insert (`id`, `user_id`, `created_by`, `updated_by`, timestamps); update of the sent columns and `updated_at` |
| `task_list` | `id` and title of `#social_<field>` | none |
| `karma_activity_log` | the caller's log for that task | insert on award, delete on take-back |
| `wallet` | none | insert when missing; `karma ± 20`, `karma_last_updated_at`, `updated_at` |

## Side effects

| When | Webhook message ([webhooks.md](../platform/webhooks.md)) |
|---|---|
| A karma log was inserted (an award) | `karma-info<\|=\|>update<\|=\|><karma log id>` |

A take-back sends no message, as in Django. Messages are queued after the transaction commits and sent in the background. No files are written.

## Caching and freshness

None on these routes. The new wallet total shows at once in the profile's `karma`. The profile `rank` and `percentile` catch up at the next snapshot, within 60 s ([ADR 0016](../../adr/0016-sixty-second-freshness.md)).

## Changes from Django

- **B2** (`api/dashboard/profile/profile_view.py:597-599`): fixed. A user with no settings row is private on `socials/{muid}/`. Django answered 500.
- **B15** (`profile_serializer.py:735-785`): made atomic. The reads, the award and the wallet update run in one transaction, with the user row and the `socials` row locked.
- Not numbered: the user-row lock also makes a first save by two simultaneous requests create one `socials` row, not two ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)).
- Not numbered: the webhook is sent in the background, after commit. Django sent it on the request thread, before the wallet update.
- **W4-LC-10**: the karma goes through the shared helper. An account already awarded is not awarded again, a deleted `#social_` task awards nothing, a missing wallet is created, and a take-back removes the logs it finds and exactly their karma. The wallet's `updated_by` is no longer changed.

Validation and the award rules otherwise follow `LinkSocials` (`profile_serializer.py:720-785`) and `SocialsAPI.put` (`profile_view.py:622-644`).

## Tests

| Test | File | Pins |
|---|---|---|
| `socials_award_and_take_back_karma` | `profile_write/socials_and_covers.rs` | +20 on a first link, the `karma-info` webhook with the new log id, trimming, no award for a changed link, −20 on clearing, length errors per field, `""` for every field without a row, a first save creating the row |
| `parallel_social_saves_keep_one_row` | `concurrency.rs` | 12 simultaneous first saves all answer 200 and leave one `socials` row |
| `logs_levels_socials_and_badges` | `profile_read.rs` | nine keys; own and public answers agree |
| `validates_only_given_fields`, `blank_means_none_or_empty` | `socials.rs` (unit) | only sent fields are validated; `null` and `""` are blank |

Parity rule `B2` in `tools/parity.py` explains the expected difference from Django.
