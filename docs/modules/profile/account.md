# Account: edit form, password, privacy (`account.rs`, `account/edit.rs`)

The caller's own account settings: the edit form (read and partial update), the password change, and the switch that makes the profile public or private.

## Routes

| Method | Path | Who may call | Handler |
|---|---|---|---|
| GET | `dashboard/profile/` | owner | `account::edit_get` (`account.rs:105`) |
| PATCH | `dashboard/profile/` | owner | `account::edit_patch` (`account/edit.rs:165`) |
| POST | `dashboard/profile/change-password/` | owner | `account::change_password` (`account.rs:118`) |
| PUT | `dashboard/profile/share-user-profile/` | owner | `account::share` (`account.rs:177`) |

Every route takes `AuthUser`: a missing or bad token gives 403 with `statusCode: 1000` ([auth-and-tokens.md](../platform/auth-and-tokens.md)). No route takes another user's id.

`DELETE dashboard/profile/` is served by the accounts crate: the soft delete of [ADR 0012](../../adr/0012-account-deletion-is-soft-delete.md) behind the password or a mailed code ([accounts/delete.md](../accounts/delete.md)).

## Behaviour

Bodies may be JSON or URL-encoded forms ([forms.md](../platform/forms.md)). A content type DRF cannot parse gives 415. Invalid JSON gives 400 `JSON parse error - …`. A JSON body that is not an object gives 400 with `response.non_field_errors: ["Invalid data. Expected a dictionary, but got <type>."]`.

### GET `dashboard/profile/`

1. Load the caller's row, if it is not suspended. Otherwise 400 `User Not Exists`.
2. Answer, in this key order:

| Key | Value |
|---|---|
| `full_name`, `email`, `mobile`, `gender` | `user` columns |
| `dob` | `YYYY-MM-DD` or `null` |
| `graduation_year` | the year on the caller's newest College link (`created_at`, then `id`, both descending) as text, or `null` when there is no link or the year is empty (Django PR #3494) |
| `communities` | ids of the caller's organisations with `org_type = 'Community'`, oldest link first (`created_at`, then `id`) |
| `district` | `{"id", "name", "state": {"id", "name", "country": {"id", "name"}}}`, or `null` when no district is set. The state and country ids and names are `null` when the district has no zone or state. |
| `department` | `{"id", "title"}` of the department on that newest College link, or `null` when it has none. Before Django PR #3494 the form read the link with the lowest `id` |

The three queries run concurrently.

### PATCH `dashboard/profile/`

A partial update. Only the fields sent are validated and written. Unknown fields are ignored.

1. Check the caller's row exists and is not suspended. Otherwise 400 `User Not Exists`.
2. If `email` is sent, not null, and another inbox than the current address once both are trimmed and lowercased (anything but text counts as another), answer 400 `email_change_requires_verification` ([email_verification/](../email_verification/README.md#behaviour)): only the verified change flow moves an account to a new address.
3. Reject a non-object JSON body (above).
4. Validate every sent field, in this order. Every error is collected, and all of them are returned together as 400 with `response: {"<field>": ["<message>", …]}`.

| Field | Rule | Messages |
|---|---|---|
| `full_name` | Text, trimmed, not null, not blank, at most 150 characters | `This field may not be null.`, `This field may not be blank.`, `Not a valid string.`, `Ensure this field has no more than 150 characters.`, `Null characters are not allowed.` |
| `email` | Only the current address, in other letters or with spaces (step 2). Text, trimmed, not null, not blank. Then three checks, each adding its own message: no other account has it (suspended accounts included), at most 200 characters, a valid address | the text messages above, then `user with this email already exists.`, `Ensure this field has no more than 200 characters.`, `Enter a valid email address.` |
| `mobile` | Text, trimmed. `null` or blank clears it (stored as `NULL`). Otherwise: no other account has it (suspended accounts included), at most 15 characters | `Not a valid string.`, `user with this mobile already exists.`, `Ensure this field has no more than 15 characters.` |
| `communities` | A JSON array, or a repeated form key. Every item must be a string id of an existing organization with `org_type = 'Community'`. Duplicates are dropped. An empty list removes every Community link. | `This field may not be null.`, `Expected a list of items but got type "<type>".`, `One or more communities are invalid` |
| `gender` | `null`, `""`, or exactly one of `Male`, `Female`, `Other`, `Prefer not to say` | `"<value>" is not a valid choice.` (the value as Python prints it, e.g. `"True"`) |
| `dob` | `null`, or a date `YYYY-MM-DD` (month and day may have one digit) | `Date has wrong format. Use one of these formats instead: YYYY-MM-DD.` |
| `district_id` | `null` or `""` clears it (DRF's related fields read `""` as null). Any other value but a boolean must be an existing `district.id`; a list or dict is looked up as Python prints it, as Django does (`platform::form::primary_key_field`) | `Invalid pk "<value>" - object does not exist.`, `Incorrect type. Expected pk value, received bool.` |

5. Apply the changes in one transaction (`apply`, `account/edit.rs:114`):
   1. Lock the caller's `user` row (`users::lock`).
   2. If `communities` was sent: delete the caller's links to Community organisations, then insert one link per id with `verified = 1`, `is_alumni = 0`, `created_by` = the caller.
   3. One `UPDATE user` with the sent columns.
6. If the unique index on `email` or `mobile` still refuses the update (a concurrent edit by someone else), answer 400 `response: {"<field>": ["user with this <field> already exists."]}`.
7. Queue the webhook message (below).
7. Answer with the edit form, exactly as `GET` would.

### POST `dashboard/profile/change-password/`

1. Validate `current_password` and `password`. Both are required text. Errors go to `response`, per field: `This field is required.`, `This field may not be null.`, `This field may not be blank.`, `Not a valid string.`.
2. **Neither value is trimmed** ([ADR 0014](../../adr/0014-passwords-are-not-trimmed.md)). The new password must have at least 8 characters that are not all whitespace (`account::new_password_problem`): `password: ["Ensure this field has at least 8 characters."]` or `["This field may not be blank."]`.
3. Read the caller's stored hash. No active row: 400 `No user data available`.
4. A `NULL` hash, or a current password that does not match: 400 `Current Password is incorrect`. The current password is checked as typed first, then trimmed, because Django stored every password it set trimmed.
5. Hash the new password as typed (`pbkdf2_sha256`, 600,000 iterations, on the blocking pool) and store it ([passwords.md](../platform/passwords.md)).
6. Answer `message.general: ["New Password Saved Successfully"]`.

### PUT `dashboard/profile/share-user-profile/`

1. Read the caller's first `user_settings` row (lowest `id`). None: 400 `No data available`.
2. Reject a non-object JSON body.
3. Decide the new `is_public`:
   - `is_public` sent: DRF's boolean spellings (`true`, `"yes"`, `"on"`, `1`, `"false"`, `0`, …). `null` gives `This field may not be null.`; anything else gives `Must be a valid boolean.`. These errors go to `message.is_public` (not `response`), as in Django.
   - Not sent, in a form body (including an empty form): `false`. DRF reads an unchecked checkbox this way.
   - Not sent, in a JSON body or with no body: the current value stays.
4. Update `is_public`, `updated_by` (the caller) and `updated_at`.
5. Answer `message.general` with `Unleash your vibe, share your profile!` when the profile is now public, or `Embrace privacy, safeguard your profile.` when it is private.

## Roles

Roles play no part in these routes. Any active, logged-in user may read and change their own account. The Community links that `PATCH` writes are organisation links, not role links.

## Data

| Route | Reads | Writes |
|---|---|---|
| GET | `user`, `district`, `zone`, `state`, `country`, `user_organization_link`, `organization`, `department` | none |
| PATCH | the same, plus `user` (uniqueness of `email`, `mobile`) and `district` | `user` (`full_name`, `email`, `mobile`, `gender`, `dob`, `district_id`), `user_organization_link` (Community links only) |
| change-password | `user.password` | `user.password` |
| share | `user_settings` | `user_settings` (`is_public`, `updated_by`, `updated_at`) |

## Side effects

| Route | Webhook message ([webhooks.md](../platform/webhooks.md)) |
|---|---|
| PATCH | `user-name<\|=\|>update<\|=\|><user id>`, after every successful save, whatever fields changed (as in Django) |
| others | none |

The message is queued after the transaction commits and sent in the background. No files are written.

## Caching and freshness

None. Every read is live. The account-state check in `AuthUser` is cached for 60 s ([auth-and-tokens.md](../platform/auth-and-tokens.md)).

A change to `is_public` applies at once to every public-profile route.

## Changes from Django

- **B12**: fixed. A security fix; the details are in the confidential blueprint.
- **B13** (`db/user.py:36`, with the unique columns at `:22` and `:24`): fixed. The uniqueness check counts every account, as the unique index does, so a clash is a 400 and not a 500.
- **B14** (`db/user.py:24`; Django stores the cleared value as `""`): fixed. A cleared mobile is stored as `NULL`.
- **B21** (`profile_serializer.py:548-550`): `communities` is sorted by link `created_at`, then `id`. Django's query had no `ORDER BY`.
- **B22** (`profile_view.py:669`): fixed. A user with no password gets 400 `Current Password is incorrect`, not a 500.
- Not numbered: the `PATCH` transaction starts by locking the user row, so simultaneous saves by one user queue instead of deadlocking ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)).
- Not numbered: a unique-index clash from a concurrent edit is a 400 with the field message, not a 500.
- Not numbered: the webhook is sent in the background. Django sent it on the request thread (P5).
- **W2-REG-36**: fixed. A security fix; the details are in the confidential blueprint. An email change is refused here (step 2) and made through `email-verification/change/`.
- **PR-3494** (Django PR #3494, open): `GET` and `PATCH` both answer `graduation_year`, because the PR adds it to `UserProfileEditSerializer`, which renders both answers. Dev's Django has no such key yet, so parity against dev sees one added key. The wave-0 rule (`tools/paritylib/wave0/rules_year.py`) accepts it only when the value is the newest College link's year read from the database, and judges any other difference in the same answer with the other wave-0 rules. The difference goes away once the PR merges.
- **B25**: fixed. Passwords are not trimmed, and a new one needs at least 8 characters that are not all whitespace ([ADR 0014](../../adr/0014-passwords-are-not-trimmed.md)). Django trimmed both and had no minimum.

Validation order and every message match `UserProfileEditSerializer` (`profile_serializer.py:536-621`), `ResetPasswordSerialzier` (`:806-808`) and `ShareUserProfileUpdateSerializer` (`:519-533`).

## Tests

| Test | File | Pins |
|---|---|---|
| `account_edit_validates_then_saves` | `profile_write/account.rs` | collected field errors, another inbox refused before any field, the same inbox in other letters saved, `communities` validation, unknown district, trimmed name, empty mobile as `NULL`, duplicate communities dropped, the `user-name` webhook, clearing fields |
| `account_edit_rejects_each_bad_field_like_drf` | `profile_write/account.rs` | every DRF message for every field, mobile clash, `gender: ""`, form bodies, `communities=` in a form |
| `change_password_checks_the_current_one` | `profile_write/account.rs` | required fields, wrong current password, the length and blank rules, the new password stored as typed, a padded current password matching a trimmed hash |
| `sharing_toggles_the_public_profile` | `profile_write/account.rs` | both messages, the public route following the switch, the error in `message`, empty form and empty JSON bodies, `No data available` |
| `parallel_community_saves_all_succeed` | `concurrency.rs` | 12 simultaneous `PATCH` with `communities` all succeed, one link per community |
| `logs_levels_socials_and_badges` | `profile_read.rs` | key order of `GET ""` |
| `gender_choices` | `account/edit.rs` (unit) | choice errors |
| `python_str_of_json_values` | `platform/src/py.rs` (unit) | values as Python prints them in messages |

Parity rules `B12`, `B14` and `B22` in `tools/parity.py` explain the expected differences from Django.
