# Tokens and authentication (`token.rs`, `auth.rs`)

## Who issues tokens

The authserver signs main-app tokens with HS256 and the shared `SECRET_KEY`. An access token's payload:

```json
{"id": "<user id>", "muid": "<muid>", "roles": [...], "expiry": "2026-12-17 10:20:30+00:00", "tokenType": "access", "iat": 1766000000}
```

There is no standard `exp` claim. Expiry is the `expiry` text, so a plain JWT library check alone never notices it. Refresh tokens (`tokenType: "refresh"`, 7 days) and Launchpad tokens are other families and must not work as access tokens.

## What `AuthUser` checks

`AuthService::authenticate` runs Django's `authenticated_payload` steps, in the same order:

| # | Check | Rejection reason (logged) | Message |
|---|---|---|---|
| 1 | `Authorization` header present and `Bearer <token>` | `missing_header`, `malformed_header` | `Invalid token header` |
| 2 | A token after `Bearer` | `empty_token` | `Empty Token` |
| 3 | HS256 signature, PyJWT 2.15's exact decoding rules | `bad_signature`, `malformed` | `Token Expired or Invalid` |
| 4 | `id` is a non-empty string | `no_user_id` | `Token Expired or Invalid` |
| 5 | `expiry` parses as `%Y-%m-%d %H:%M:%S%z` and is in the future | `bad_expiry`, `expired` | `Token Expired or Invalid` |
| 6 | Token family is main access (not refresh, not Launchpad) | `wrong_family` | `Token Expired or Invalid` |
| 7 | The user exists and `suspended_at`/`suspended_by` are NULL | `account_inactive` | `Token Expired or Invalid` |

Every rejection answers 403 with `statusCode: 1000`. Every rejection except a missing header is logged and counted in `mulearn_token_rejected_total{reason}`. Expiry is logged at info level, the rest at warn.

Step 7 is cached for 60 s per user (moka, up to 200,000 entries), the same bound Django uses. Suspensions are often written straight to SQL, so no signal is sent, and the TTL is what bounds them: a suspended user is refused within a minute.

`token.rs` does no I/O. It is tested against vectors checked with PyJWT 2.15.1 and Django's `_check_main_claims`, plus property tests (`token_tests.rs`).

## How handlers use it

```rust
// login-only: the extractor runs before the handler body
pub async fn own(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> { … user.id() … }

// public: no AuthUser, and the Authorization header is never read
pub async fn public(State(st): State<ProfileState>, Path(muid): Path<String>) -> ApiResult<Response> { … }
```

The extractor stores the checked user in the request's extensions, so a second extraction in the same request does not check again.

## Roles

Authentication answers one question: is this an active account with a valid access token? It does not look at roles. The token's `roles` claim can be stale and is not trusted. Routes that depend on roles read `user_role_link` (verified links) or `mentor_scope_grant` themselves. See [roles/README.md](../../roles/README.md#how-access-is-decided).

## Changes from Django

- Django's default auth mode was `"log"`: an undeclared view was served and only logged (P7). In Rust a handler is public or login-only by its signature ([ADR 0005](../../adr/0005-deny-by-default-auth-extractor.md)).
- Behaviour is otherwise identical, by design: a token is valid in Rust if and only if it is valid in Django.
