# Email verification

The `email_verification` crate proves that a person reads the inbox of an address: before an account is created with it, for the signed-in account's own address, and for the address an account moves to. Django on dev has no such routes (W2-REG-37); the contract is the one the email verification design set out and the dashboard's screens for it were built against (the `feat/futuremug-sso` branches of the backend and the dashboard).

## Routes

| Purpose | Route (`/api/v1/…`) | Access | Answer |
|---|---|---|---|
| Mail a signup code | `register/email-code/` (POST `{email}`) | anyone | `{expires_in, resend_after, sent_to}` |
| Trade it for a signup token | `register/email-code/verify/` (POST `{email, code}`) | anyone | `{email_verification_token, expires_in}` |
| The account's address and its proof | `email-verification/status/` (GET) | login | `{email, verified, verified_at, via, has_password}` |
| Mail a code to it | `email-verification/verify/request/` (POST) | login | as the signup code, or `{already_verified: true}` |
| Prove it | `email-verification/verify/confirm/` (POST `{code}`) | login | `{verified: true, verified_at}` |
| Mail a code to a new address | `email-verification/change/request/` (POST `{new_email, current_password}`) | login | as the signup code |
| Move to it | `email-verification/change/confirm/` (POST `{code}`) | login | `{email, verified: true}` |

## Behaviour

- **Codes.** Six digits, mailed with the `mu_celery.task.send_email` task (template `email_verification/code.html`, its arguments hidden from Celery's logs). Only an HMAC under `SECRET_KEY` is kept, in Redis (Django's cache database, under `mulearn-rs:emailcode:` keys). A code lives ten minutes and takes five guesses (`attempts_left` counts down); a new one may be asked for after a minute (`code_cooldown` with `retry_after`), and one address gets five an hour (`code_rate_limited`). Spaces and dashes in a typed code are ignored. Each step is a Lua script, so racing requests cannot share a slot or both use one code.
- **Limits per caller.** 60 code mails and 300 code checks an hour per client address on the signup routes; 30 requests an hour per user on the account routes. A refusal is `code_rate_limited` with `retry_after`.
- **Addresses** are trimmed and lowercased where they enter. An address another account has (suspended ones too) is `email_taken` (409).
- **Signup token.** A signed token for the address, valid an hour; `POST register/` takes it as `email_verification_token` and records the proof once the account exists.
- **Email change.** An account with a password must give it (`password_required` / `invalid_password`, 403); the confirm locks the user row, refuses an address taken meanwhile, and records the change as the proof (`email_change`).
- **A changed address is unproven** (W2-REG-38). Every route that changes an email (the change above, and an Admin's edit in `dashboard/user/`) clears the proof unless the change itself proves the new address, deletes the user's password reset links and login OTPs (mailed to the old inbox), and drops codes still waiting. A proven old inbox gets a notice (template `email_verification/email_changed.html`).
- **Account erasure.** `dashboard/profile/delete-code/` (served by accounts) mails a code with the purpose `delete` to an account without a password; `DELETE dashboard/profile/` takes it as that account's proof ([accounts/delete.md](../accounts/delete.md)). Erasing an account drops every code still waiting for it.
- **Other proofs.** A Google signup whose address Google checked (`google`); a password reset completed with a link (`password_reset`), which reached the current address because email changes revoke links.
- **The profile edit refuses an email change** (`email_change_requires_verification`, W2-REG-36): an `email` that is sent, not null, and another inbox once normalised (anything but text counts as another) is refused before any field is checked. The same address in other letters or with spaces is still saved, and keeps its proof. The change flow above is the only way for the owner.
- **Refusals** are `{"hasError": true, "statusCode": s, "message": {"general": [text], "error_code": code}, "response": {...}}` with the HTTP status `s`. Redis or the mail queue being away when a code is sent is `mail_send_failed` (503), and a code that could not be mailed is not charged. Redis being away when a code is checked is `service_unavailable` (503), a key beyond the design, whose Django answered 500. Code scripts get a second to answer, not the 100 ms of best-effort cache calls: they fail closed, so a slow answer refuses the request.
- **Lock order.** A password reset confirm locks the user row before the link, the order an email change takes them, so the two never deadlock.

## Data

Writes `user.email_verified_at` and `user.email_verified_via` (alter 2.01, the same columns as the design's alter) and, on an email change, `user.email`; deletes `forgot_password` and `otp_verification` rows. Keeps codes in Redis only.

## Cutover

- The Python worker must have the two mail templates before these routes serve users: they are in [worker_templates/](../../../worker_templates/README.md), to be copied into the worker's `api/templates/`. Without them the worker fails to render and no code arrives. `code.html` gets `purpose` (`signup`, `account`, `change` or `delete`); a `delete` code's mail has the subject "Your µLearn account deletion code" and must be worded for a deletion.
- The dashboard's screens (Account settings, the signup step, the profile nudge, the read-only email in Edit Profile) are on its `feat/futuremug-sso` branch.
- The `password_reset` proof relies on W2-REG-38: it is sound once every route that changes an email (the profile edit, `dashboard/user/` edits) is served by Rust.
- The authserver's protected identity routes for express signup (design C) are not ported here.

## Tests

`crates/server/tests/api/email_verification/` (`signup.rs`, `account.rs`, `change.rs`): codes are read back from the mails queued on the test broker. The hooks in other modules are tested with them: the profile edit's refusal (`profile_write/account.rs`), an Admin's move of the address (`users/admin_write.rs`) and the reset's proof (`users/reset.rs`). Unit and doc tests in `crates/email_verification/src/`.
