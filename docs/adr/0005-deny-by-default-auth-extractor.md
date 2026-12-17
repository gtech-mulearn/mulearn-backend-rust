# 0005. Authentication is an extractor: login-only or public, nothing in between

- Status: Accepted
- Date: 2026-12-16
- Deciders: migration lead

## Context

Django decides access with:
- permission classes (`CustomizePermission`, `OptionalAuthentication`);
- role decorators;
- a global default mode, `SECURITY_DEFAULT_AUTH_MODE`.

On `dev` that mode is `"log"` (`utils/default_auth.py`): a view with no declared rule is served and only logged. A forgotten label leaves a view open. Checks are also spread across views, serializers and helpers, so reading one view does not tell you who may call it.

## Decision

- A handler that takes `AuthUser` as an argument is login-only. A handler that does not is public. The router has no other mode.
- `AuthUser` runs every check Django's `authenticated_payload` runs, in the same order:
  - the `Bearer` header;
  - the HS256 signature;
  - the claims: `id`, the `expiry` text and the token family (access, not refresh, not Launchpad);
  - the account exists and is not suspended. This is cached for 60 s, the same bound Django uses.
- Public handlers never read the `Authorization` header, so a visitor with an expired token still gets the public page, as with Django's `@public_endpoint`.
- Role and scope rules, when a route needs them, are explicit code in the handler or the domain function. They read verified role links from the database, never the token's `roles` claim (Django moved to verified links in December 2026).

## Consequences

- Who may call a route is visible in its signature, and the compiler enforces it. The [roles](../roles/README.md) and [module](../modules/) pages list it per route.
- A refused token always gives the 403 + `statusCode: 1000` body the clients expect.
- Later waves need role and scope checks (campus lead, mentor scopes, admin capabilities). Each check will be a small typed extractor or a domain function, never a default mode.

## Alternatives considered

- **A middleware with a list of public paths.** The list drifts from the routes, and a new route is public by accident or private by accident.
- **Trust the JWT `roles` claim.** It can be stale or wrong. Django on dev stopped trusting it on 2026-12-12 and reads verified role links from the database instead.
