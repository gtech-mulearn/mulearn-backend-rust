# 0014. Passwords are not trimmed

- Status: Accepted (product owner, 2026-12-17: "no" to trimming)
- Date: 2026-12-17
- Deciders: product owner

## Context

DRF's `CharField` trims leading and trailing whitespace by default. Two backend paths use it for passwords:

| Path | Where | Trims? |
|---|---|---|
| Signup `/api/v1/register/` | `api/register/serializers.py:461-476` (model field becomes a `CharField`) | Yes |
| Change password | `ResetPasswordSerialzier`, `api/dashboard/profile/profile_serializer.py:806-808`, both fields | Yes |
| Rust change password | `crates/profile/src/account.rs`, `trim: true` | Yes (copied from Django) |
| Reset-password confirm | `api/dashboard/user/dash_user_views.py:531-536` | No |
| Backend login proxy and Rust login proxy | `api/auth/auth_views.py:160-171`, `crates/identity` | No |
| Authserver login, signup and reset (production and dev OIDC) | `muauth/views.py`; dev forms use `strip=False` | No |
| Dashboard and app (login, register, change, reset) | all schemas and screens | No |

The first blueprint said Rust trims "because the login form trims too". **That was wrong.** No client and no authserver path trims. Only the two backend forms do. This causes three faults today:

1. **Change password with an edge space** stores the trimmed hash. The user then cannot log in with what they typed.
2. **Signup with an edge space** stores the trimmed hash, but auto-login sends the raw value to the authserver.
   - Since 2026-07-17, the failed auto-login deletes the new user, so the signup fails.
   - Before that date, the account was kept. Accounts with a trimmed hash can therefore exist.
3. **A user whose real password has an edge space** (set through reset, which is raw) cannot change it in settings, because the current password is trimmed before the check.

How many accounts are affected cannot be told from the hashes. The backend also enforces no minimum length: only the clients require 8 characters.

## Decision

- **Rust change-password** (wave 0, `POST change-password/`):
  - The new password is stored exactly as typed.
  - The current password is checked raw first. If that fails and trimming would change it, it is checked trimmed. This keeps users from fault 1 able to change their password.
  - Server-side rule for the new password: at least 8 characters, and not only whitespace. The dashboard and the app already require 8, so no client sees a new error.
- **Signup** (wave 2) stores the raw password with the same rule. This also fixes fault 2.
- **Reset confirm** (wave 2) requires the field and applies the same rule. A missing value no longer sets an unusable password.
- **Clients need no change.** They could add a hint that spaces at the start or end count.
- **Optional, outside this repository:** the authserver could retry a failed login with the trimmed value and, on success, re-hash the raw value. This moves old trimmed accounts to raw hashes and counts them. It would be removed after a few months.
- The change is logged as a latent bug and classed INTENDED in parity (ADR 0003).

## Consequences

- No one is locked out: login never trimmed, so moving the backend to raw only removes the mismatch.
- Users with a trimmed hash keep logging in without the spaces until they reset or change their password.
- While change-password is split between services, behaviour depends on which one answers. Route-by-route cutover (ADR 0001) sends the whole route to Rust at once, so this is a short window. Changing Django's serializer to `trim_whitespace=False` in the same release closes it fully.
- The Rust docstring that repeated the wrong claim is corrected.

## Alternatives considered

- **Keep trimming everywhere, and add trimming to login and the authserver.** That changes the authserver and every client to match a DRF default nobody chose.
- **Stop trimming without the trimmed fallback on the current password.** Users from fault 1 could not change their password from settings.
