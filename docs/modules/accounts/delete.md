# Erasing one's own account

`DELETE dashboard/profile/` erases the caller's own account. It is the soft delete of [ADR 0012](../../adr/0012-account-deletion-is-soft-delete.md): the `user` row stays, and the account is suspended and marked deleted by itself. Django hard-deleted the row (`profile_view.py:127-133`). No first-party client calls the route today: the dashboard and the app send people to support.

The handlers are in `crates/accounts/src/delete.rs`. The erasure steps are in `crates/users/src/erase.rs`, which the Admin erase (`DELETE dashboard/user/{id}/`, [users/](../users/README.md)) uses too.

## Request

| Route (`/api/v1/…`) | Body | Answer |
|---|---|---|
| `dashboard/profile/delete-code/` (POST) | none | `{expires_in, resend_after, sent_to}`; for an account that has a password, `password_required` |
| `dashboard/profile/` (DELETE) | `{password}` for an account with a password, `{code}` for one without | 200, `general: ["User deleted successfully"]`, `response: {}` |

Both routes need a login: without a valid token the answer is 403 with `statusCode` 1000. The body may be JSON or a form. A client learns which proof to ask for from `has_password` in `email-verification/status/` ([email_verification/](../email_verification/README.md)).

Refusals have the email verification shape: `{"hasError": true, "statusCode": s, "message": {"general": [text], "error_code": code}, "response": {...}}`.

| `error_code` | Status | When |
|---|---|---|
| `password_required` | 403 | The account has a password and the body gives none. A code does not count for it. |
| `code_required` | 403 | The account has no password and the body gives no code. |
| `invalid_password` | 403 | The password is wrong, or it changed between the check and the erasure. |
| `invalid_code` | 400 | The code is wrong; `attempts_left` counts down from five. |
| `code_expired` | 400 | No live code: it expired or was used, or the account's address changed after the code was mailed. |
| `code_rate_limited` | 429 | The account made more than ten deletes and code requests in an hour; `retry_after`. Each wrong password costs one. |
| `code_cooldown`, `mail_send_failed` | 429, 503 | As for every mailed code. |
| `user_not_found` | 404 | The account went away during the request. |

## Steps

1. Count the request against the account's ten an hour, and read the account. A suspended or erased account's token is already refused.
2. Check the proof outside the transaction. A password is checked against the stored hash on the blocking pool, so the row is never locked during the 600,000 PBKDF2 rounds. A code is used up when checked, whether or not the erasure then happens.
3. In one transaction:
   1. Lock the user row ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)).
   2. Check that the hash, or the address the code went to, is still the account's.
   3. Erase the account:
      - `suspended_at` and `deleted_at` are set to now;
      - `suspended_by` and `deleted_by` point at the account;
      - `user_settings.is_public` becomes 0 and `discord_id` becomes NULL;
      - the account's cover on R2, if any, becomes private (it stays attached for a restore);
      - the account's push devices, password-reset links and login OTPs are deleted.
   4. Write a `USER_DELETE` audit row with the person as actor and subject.
4. After the commit:
   - this process refuses the person's tokens at once; other Rust processes and Django follow within 60 seconds ([ADR 0005](../../adr/0005-deny-by-default-auth-extractor.md));
   - Django's and Rust's cached roles go stale;
   - the account's waiting codes for verification, email change and deletion are dropped;
   - the profile and cover pictures on disk move out of public reach.

## Changes from Django

| Number | Change |
|---|---|
| W2-REG-19 | A soft delete: nothing that belongs to other people is deleted or reassigned, and the erasure cannot fail half-way with a 500. |
| W2-REG-22, W2-REG-23, W2-REG-29, W2-REG-30 | Sensitive: see the confidential list. |

## Cutover

- **Clients.** No client calls the route. A client asks for the password, or, for an account without one, calls `delete-code/` and asks for the code. It then sends DELETE with a body: axios takes it as `data`, Dart's `http.delete` as `body`. The UI text must name the 30-day grace period (ADR 0012), not "permanent".
- **Mail template.** The code mail uses `email_verification/code.html`, with `purpose: "delete"` and the subject "Your µLearn account deletion code". The template must word the mail for a deletion. It is the same template the email verification routes are waiting for.
- **Until the route moves,** nginx sends it to Django, whose hard delete stays live.
- **Not done yet:**
  - revoking the account's authserver sessions and refresh tokens, because the authserver has no route for it;
  - the 30-day purge job;
  - restoring an account during the grace period, which is a support action.

## Tests

`crates/server/tests/api/accounts/delete.rs` covers:
- the password path and the code path;
- a code for an address the account left;
- the limit;
- the profile route keeping its GET and PATCH.

`users/admin_erase.rs` covers the shared steps for the Admin erase. Unit tests in `delete.rs` cover which proof an account must give and when a proof still holds. The `email_verification` tests cover the delete purpose and its refusals, and `platform::auth` covers forgetting an account's cached state.
