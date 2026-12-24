# Signup: `POST register/`

Django's `RegisterDataAPI` (`api/register/register_views.py`), with spec A's rule that an address is proven before an account is created ([email verification](../email_verification/README.md)). The route is public. A client address gets 10 signups an hour; the 11th is 429.

Code: `crates/accounts/src/register/` (`mod.rs` the steps, `form.rs` the checks, `create.rs` the rows, `google.rs` the Google path) and `crates/identity/src/authserver.rs` (the token calls).

## Request

The body is JSON or a form ([forms.md](../platform/forms.md)) with these top-level keys:

| Key | Meaning |
|---|---|
| `user` | the new account (required, an object) |
| `referral` | who referred the user (optional, an object) |
| `email_verification_token` | the signup token from `register/email-code/verify/` (classic signup) |
| `tempToken` | the authserver's Google session (Google signup) |

Top-level values that are falsy in Python are dropped first, as Django's `if value` did. Any other key, at the top or inside `user` or `referral`, is refused as `{key: ["Unknown field."]}`, as Django's strict serializers (`mulearnbackend/__init__.py`) refuse it. That includes the retired KKEM `integration` body (W2-REG-8).

| `user` field | Rule |
|---|---|
| `full_name` | required; the profile's name rules |
| `email` | required; trimmed and lowercased; an address any account holds, suspended or deleted ones too, is "user with this email already exists." |
| `password` | classic signup: required ("Password is required for email registration."); 8 to 200 characters ([ADR 0014](../../adr/0014-passwords-are-not-trimmed.md)), never trimmed. Dropped on the Google path |
| `dob`, `gender` | optional; a date, one of the profile's genders |
| `role` | optional; the id of Student, Mulearner, Mentor, Enabler or Company. Without one the account is a Mulearner |
| `district` | optional; a district id, null allowed |
| `area_of_interest` | optional; a list of active interest group ids, repeats dropped, at most 3 ("Cannot select more than 3 interest groups") |
| `preferred_mentor_tier` | optional; `IG_MENTOR` or `COMPANY_MENTOR`, and only with the Mentor role ("Only mentors can choose a mentor type."). `CAMPUS_MENTOR` is refused: a Campus Lead assigns it |

`referral` takes `muid` (an account that is neither suspended nor deleted), `invite_code` (from `mucoin_invite_log`), `user` and `is_coin`. An invite code wins over a muid and records `is_coin` true; a muid alone records false. With neither the answer is "Please provide either a referral μID or an invite code".

Field errors come back together in DRF's shape inside `message`, fields in the serializer's order; `referral` and `user` errors are nested under their key.

## Steps

1. **Throttle**, then parse the body.
2. **Prove the address.**
   - With `tempToken`: the authserver's `google/verify-temp-token/` gives Google's address and name. The address replaces any `email` in the form; Google's name is used only when the form has none. The address counts as proven only when Google's `email_verified` claim is true; without it the answer is `email_verification_required`.
   - Otherwise the normalised `email` must match a signup token that is still valid, else `email_verification_required` (400) before any field is checked.
3. **Google retry.** When the Google address already has an account, no new one is made. A password-less account that is neither suspended nor deleted gets fresh tokens (the orphan of an earlier attempt), on the terms of W2-REG-43. A mentor type sent on this retry is stored only when it is valid, the account has a Mentor role and none is stored yet. A password-holding or deleted account answers "An account with this email already exists. Please sign in normally.", and a suspended one "This account has been suspended."
4. **Check the form**, then **write the account** in one transaction: `user` (its address marked proven, `email_verified_via` `signup` or `google`), `wallet`, `socials`, `user_settings`, `user_lvl_link` (level 1, grit 100), `user_role_link` (verified for Student and Mulearner), `user_ig_link` and `user_referral_link`.
5. **Get tokens** from the authserver: `user-authentication/` with the muid and password, or `token-verification/{id}/` with the protection key for a Google account. When the authserver refuses, the account is deleted again and the answer is 400 with its message.
6. **Queue the welcome mail** (`mu_celery.task.send_email`, template `user_registration.html`, its arguments hidden from Celery's logs) and answer the tokens plus `data: {id, muid, email, role, full_name}`. `role` is the title of the user's Mentor or Enabler role, else null.

## The muid

The muid is the lowercased ASCII letters and digits of the name (85 at most, `user` when none are left), then `@mulearn`. A taken muid gets `-1`, `-2` and so on. One query reads the taken ones, and a signup that loses a race for a muid tries the next.

## Configuration

Reads `AUTH_DOMAIN` and `PROTECTED_API_KEY` (the key of the authserver's internal routes) from the same `.env` as Django. Without the key a Google signup answers "Auth service is temporarily unavailable. Please try again." Tests set their own key and never use the real one.

## Changes from Django

| Number | Change |
|---|---|
| W2-REG-2 | The password is not trimmed and needs 8 to 200 characters. |
| W2-REG-3 | A suspended holder of the address, or a racing signup, is a field error, not a 500. |
| W2-REG-4 | Two signups with one name both succeed (Django: one 500). |
| W2-REG-5 | muids keep only letters and digits (Q5). |
| W2-REG-6 | An unknown invite code is 400 "Invalid invite code" (Django: 500). |
| W2-REG-7 | The authserver's refusal reaches the user as text, not as a dict's repr. |
| W2-REG-8 | The KKEM `integration` body is retired; it is an unknown field. |
| W2-REG-9 | Interest groups must be active and within the limit, and are checked in one query. |
| W2-REG-24 | The Google retry compares the normalised addresses byte for byte, not under the collation. |
| W2-REG-25 | The address is proven before the account exists (Q1, Q6). |
| W2-REG-43 | Sensitive: see the confidential list. |
| W2-REG-28 | 10 signups an hour per client address. |
| W2-REG-39 | A referral with both a muid and an invite code uses the invite (Django: 500). |
| W2-REG-40 | A repeated interest group is dropped (Django: a unique-key 500). |
| W2-REG-41 | A Google signup with a `user` that is not an object is a shape error before the Google session is spent, and one without a name is a field error (Django: 500 for both). |
| W2-REG-42 | A mail queue that cannot take the welcome mail is logged; the new account still gets its answer (Django: 500 after the account was made). |

## Cutover

- The dashboard must send `email_verification_token` (its `feat/futuremug-sso` branch) before this route moves, or every classic signup is refused.
- The authserver must put `email_verified` in the Google session, or every Google signup is refused.
- Fix W2-REG-32 in the Discord bot first: the new password rule makes refused signups more common.
- The bot sends keys the strict serializers refuse; Django refuses them too, so the bot already sees that error.

## Tests

`crates/server/tests/api/accounts/register/` runs against the fake authserver in `common/upstream.rs`:

- `classic.rs`: a proven signup and its rows, twin and folded muids, nothing written before proof, the password rules, the undo when the authserver refuses, the throttle.
- `google.rs`: a new account, the orphan retry with its mentor type and proof, the accounts never handed over (password, suspended, deleted, W2-REG-24), refusals, the protection key.
- `checks.rs`: unknown keys at every level, every field error at once, the mentor type, a held address, racing signups, interest groups, referrals.

Unit and doc tests in `crates/accounts/src/register/` and `crates/identity/src/authserver.rs`.
