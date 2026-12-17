# Password hashes (`password.rs`)

Rust reads and writes Django's password format, so either backend can check a password the other set.

```
pbkdf2_sha256$600000$<salt>$<base64 hash>
```

| Function | Use |
|---|---|
| `check(password, encoded)` | Verifies `pbkdf2_sha256` and `pbkdf2_sha1` hashes with any iteration count. Constant-time compare. Unusable hashes (`!…`), empty strings and unknown algorithms never match, and an unknown algorithm is logged. |
| `make(password)` | A new `pbkdf2_sha256` hash with 600,000 iterations (Django 4.2's default) and a fresh 22-character salt. |
| `check_async`, `make_async` | The same, on tokio's blocking pool. Hashing costs about 150–300 ms of CPU and must not block the async workers. |

Tested against hashes produced by Django itself.

## Who uses it

Only `POST dashboard/profile/change-password/` in wave 0. Logins go to the authserver through the [identity proxies](../identity/README.md), so Rust never checks a password at login.

## Changes from Django

**Fix (B22):** For accounts with no password (OTP and social sign-in accounts: 9 of 305 users on dev), Django's `check_password(x, None)` raised `TypeError` and change-password returned 500. Rust answers 400 `Current Password is incorrect`.

## Trimming

Today the change-password route trims both passwords, as DRF's `CharField` does. [ADR 0014](../../adr/0014-passwords-are-not-trimmed.md) records the decision to stop, and the order of changes it needs.
