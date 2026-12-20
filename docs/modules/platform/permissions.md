# Permissions (`permission.rs`, `permission_rules.rs`, `capability.rs`)

[ADR 0021](../../adr/0021-permissions-named-in-code-roles-as-data-later.md): handlers ask for a named permission, never for a role title. One table, `RULES`, says which roles grant each permission today. The same table is printed in [permission-matrix.md](../../roles/permission-matrix.md#permissions), and a unit test fails when the two differ.

## Asking for a permission

```rust
// everywhere, or Django's 403
st.core.permissions.require(&user, Permission::LocationWrite).await?;

// everywhere or in some interest groups, or Django's 403 when nowhere
match st.core.permissions.require_somewhere(&user, Permission::CommunityPartnerWrite).await? {
    Access::Everywhere => { … }
    Access::InIgs(ids) => { /* every IG touched must be in `ids` */ }
    Access::Nowhere => unreachable!(),
}
```

Call it first in the handler, before reading the body, so the order of refusals is Django's: a bad token (403, `statusCode: 1000`, from `AuthUser`), then a missing permission (403, `statusCode: 403`, "You do not have the required role to access this page."), then validation (400).

## Where grants come from

| Step | Rule |
|---|---|
| Rows | `user_role_link` with `verified = 1` and `is_active = 1`, joined to `role.title` (Django's `verified_role_titles`) |
| Legacy titles | `"{code} CampusLead"` also counts as `"{code} CampusIGLead"` (renamed in release 1.91, Django's `_with_renamed_role_titles`) |
| Matching | Exact, in Rust. The collation folds case and accents, so the database never decides whether `ai IGLead` leads `AI` |
| Per-IG leads | `"{code} IGLead"` grants a rule with `per_ig_lead` inside the interest group whose `code` is exactly `{code}`. `"{code} CampusIGLead"` and `"{code} CampusIGCoLead"` grant nothing ([ADR 0032](../../adr/0032-ig-leads-edit-their-own-igs-partners.md)) |
| Data roles | `Student`, `Mentor`, `Enabler` and interest-group member labels never grant a permission; a test checks `RULES` |
| Capabilities | A rule with `capability` also grants everywhere to holders of that dynamic management type (`capability.rs`): a `dynamic_user` row naming the user (ids compared without spaces, case or hyphens), or a `dynamic_role` row naming a role the user holds, title matched exactly. Django's `capability_required`, `allow_admin=True` |
| Refusal | 403, statusCode 403. The text is `ROLE_REQUIRED_MESSAGE`, or `PERMISSION_REQUIRED_MESSAGE` ("You do not have permission to access this resource.") for a rule with a capability, as in Django |

## Cache

A user's role set is cached for 60 s (moka, 100,000 users), Django's `VERIFIED_ROLES_CACHE_TTL`. Each entry carries Django's per-user version from Redis (`:1:verified_roles:version:<id>`), read before the rows on every check:

- Django bumps the version whenever a role link is saved or deleted (its `UserRoleLink` signals). Rust sees the new version on the next check and reloads, so a revoked role stops working at once in both systems.
- `Permissions::invalidate(user_id)` drops the local entry and bumps the same key. Call it after Rust writes a user's role links: Django's signals do not see SQL written by Rust.
- A version written before the rows were read can never be stored under a newer one, so a slow reader cannot bring a removed role back.
- Without Redis, or when it does not answer within 100 ms, the version is `0` and the 60-second TTL alone bounds staleness, as before. Such failures count `mulearn_django_cache_errors_total{op="role_version"}`.

The grants of a capability type are cached for 60 s ([ADR 0016](../../adr/0016-sixty-second-freshness.md); Django keeps them 5 minutes) under Django's single version `:1:dynamic_access:version`, read before the rows. Django bumps it on every grant change, so a removed grant stops working at once. A missing version is created from the clock with no expiry, as Django's `cache.add(..., None)` does. Rust writes no grants yet.

## Adding a permission

1. Add a variant to `Permission`, append it to `Permission::ALL` and its `Rule` to `RULES` at the same position, with the Django check it copies.
2. Add the row to the `Permissions` table in `docs/roles/permission-matrix.md` (the unit test prints the expected row).
3. Add the routes to part 1 of the matrix.

## Tests

- `permission_tests.rs`: table order and names, data roles, exact matching, Django's cache keys, the documented table.
- `crates/server/tests/api/permissions.rs`: verified and active links only, scoped IG access with exact codes, the cross-system version bump, all on probe routes against `mu_test` and Redis.
