# Identity: login proxies (`crates/identity`)

The identity module forwards the four login calls to the authserver and wraps the answer in the μLearn envelope. The login calls hold no passwords, issue no tokens and read no database tables. Since wave 2 the module also serves the password reset under `dashboard/user/` (`forgot-password/`, `reset-password/verify-token/{token}/`, `reset-password/{token}/`), which reads `forgot_password` and writes the `user` password; it is described with the other user routes in [users/](../users/README.md#behaviour). Token **checking** is a platform service: see [auth-and-tokens.md](../platform/auth-and-tokens.md).

All four login routes are **public**, because the caller has no access token yet. So are the three reset routes.

## Routes

| Method | Path | Access | Body read | Sent to the authserver (`AUTH_DOMAIN` + path) | Body sent |
|---|---|---|---|---|---|
| POST | `auth/user-authentication/` | public | `emailOrMuid`, `password` | `/api/v1/auth/user-authentication/` | `{"emailOrMuid", "password"}` |
| POST | `auth/google-mobile/` | public | `id_token`, else `idToken` | `/api/v1/auth/google-mobile/` | `{"id_token"}` |
| POST | `auth/apple-mobile/` | public | `identity_token`, else `identityToken`; optional `email` | `/api/v1/auth/apple-mobile/` | `{"identity_token", "email"?}` |
| POST | `auth/refresh-token/` | public | `refreshToken`, else `refresh_token` | `/api/v1/auth/get-access-token/` | `{"refreshToken"}` |

The body may be JSON, a URL-encoded form or multipart, as with every Django view ([forms.md](../platform/forms.md)). Only the listed fields are forwarded. Anything else in the body is dropped.

## Behaviour

1. **Parse the body.** A required field that is missing, empty or otherwise falsy gives a 400 before any network call:

   | Route | Message |
   |---|---|
   | user-authentication | `Email and password are required` |
   | google-mobile | `ID token is required` |
   | apple-mobile | `Identity token is required` |
   | refresh-token | `Refresh token is required` |

2. **Send** `POST <AUTH_DOMAIN><path>` with a JSON body and the request's `x-request-id` header, so the authserver's logs can be matched to ours ([ADR 0018](../../adr/0018-request-id-on-every-request.md)). It uses the shared HTTP client: 5 s to connect, 30 s for the whole call ([http-and-telemetry.md](../platform/http-and-telemetry.md)).
3. **Interpret the answer** (`interpret`, `crates/identity/src/lib.rs:50`), with Django's rules:
   - The body is not JSON, or the authserver cannot be reached: 400 `Authentication server error. Please try again.`
   - A timeout: 400 `Authentication server timeout`.
   - JSON that is not an object: 400 with the route's failure text (`Authentication failed`, or `Token refresh failed` for refresh).
   - `hasError` is truthy, or the status is 400 or higher: 400 with the first entry of `message.general` (a list or a string). If there is none, the route's failure text.
   - Otherwise success: 200, with the upstream `response` value as `response`. The three login routes add the message `Access Granted`; refresh has no message.

Passwords are forwarded exactly as typed. Nothing is trimmed ([ADR 0014](../../adr/0014-passwords-are-not-trimmed.md)).

## The authserver client for signup

`crates/identity/src/authserver.rs` holds the three calls signup makes ([accounts/signup.md](../accounts/signup.md)). Each is a form POST with the `x-request-id` header and a 13 s limit, as Django's helpers sent them:

| Call | Path | Body | Protection key |
|---|---|---|---|
| `token_for_password` | `/api/v1/auth/user-authentication/` | `emailOrMuid`, `password` | no |
| `token_for_user` | `/api/v1/auth/token-verification/{id}/` | none | yes |
| `google_profile` | `/api/v1/auth/google/verify-temp-token/` | `tempToken` | yes |

The protection key is `PROTECTED_API_KEY`, sent as the `protectionKey` header; when it is not set the call is not made and the answer is "Auth service is temporarily unavailable. Please try again." So is a network failure. A body that is not a JSON object, or a success without an object `response`, is "Auth service returned an unexpected error. Please try again." A refusal (status 400 or more, or `statusCode` other than 200) gives the first `message.general` text, or a message string, else the call's own text. Google's address must be non-empty text ("Google verification returned no email."), and it counts as checked only when `email_verified` is `true`.

## Roles

Roles play no part in these routes. The authserver puts a `roles` claim in the access token it issues. The Rust service never trusts that claim: every role rule reads verified role links from the database ([ADR 0005](../../adr/0005-deny-by-default-auth-extractor.md)). See [roles/](../../roles/README.md).

## Data

None. The module makes one outbound HTTP call per request.

## Caching and freshness

None. Every call goes to the authserver.

## Changes from Django

The proxies follow Django's `_forward_to_auth` (`mulearnbackend/api/auth/auth_views.py:18-69`) message for message. Dev's version already fixed the older crash cases (a non-JSON body, a non-dict body, an error status without `hasError`), so no latent bug was logged here.

- Django logs an unreachable authserver through `hidden_error`. Rust logs a `warn` event with the path. Neither puts upstream details in the response.
- Rust uses the shared connection pool to the authserver. Django opens a new `requests` connection on every call.
- W5-KKM-5 (wave 5b): `auth/user-authentication/` and `integrations/kkem/login/` share one per-client limit, `identity::LOGIN_RATE` (60 a minute, times `MULEARN_RS_THROTTLE_FACTOR`; Django had none, and the authserver only locks an account after failed attempts), checked before the body is parsed; past it the answer is 429. See [integrations/](../integrations/README.md).

Django's `api/auth/urls.py` has no other route, so nothing under `auth/` stays on Django.

## Tests

`crates/server/tests/api/identity.rs` runs every case against a local fake authserver (`AUTH_DOMAIN=http://127.0.0.1:<port>`). It never calls the real one.

| Test | What it pins |
|---|---|
| `login_proxy_follows_django_rules` | Success, form bodies, refusal messages from a list, a string, a non-object body and an HTML body, and a missing password |
| `token_proxies_forward_the_right_field_names` | The field names forwarded for Google, Apple and refresh, including the camelCase fallbacks |
| `unreachable_authserver_is_a_400_not_a_500` | A refused connection gives the server-error message |

The doc test on `interpret` and the unit tests in `lib.rs` cover the message rules without a network.

## Performance

Each proxy's time is mostly the authserver's. In the wave 0 per-operation benchmark the proxy runs against a local fake authserver, so the numbers measure the proxy's own overhead. See [performance/](../../performance/README.md).
