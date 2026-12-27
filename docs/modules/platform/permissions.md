# Permissions (`permission*.rs`, `capability*.rs`)

[ADR 0021](../../adr/0021-permissions-named-in-code-roles-as-data-later.md): handlers ask for a named permission, never for a role title. One table, `RULES`, says which roles grant each permission today (`permission_rules.rs` and `permission_rules_2.rs`, joined at compile time; the names are in `permission_names.rs`). The same table is printed in [permission-matrix.md](../../roles/permission-matrix.md#permissions), and a unit test fails when the two differ.

Each `Rule` is one entry of the catalogue (roles-as-data plan, 4.1):

| Field | What it holds |
|---|---|
| `name` | `area.action`, stable; `Rule::area()` is the part before the dot |
| `label` | What the role editor shows; distinct across the table |
| `grant` | Who holds it today, a `Grant`: the titles that grant it everywhere, whether `"{code} IGLead"` grants it in that group, and a capability type. The actions split from one area share one `Grant` value, so their default holders cannot drift apart |
| `sensitive` | Whether holding it lets someone give access: the meta areas of the plan's rule 15 (role, capability and user management, role verification). A test keeps those areas Admin-only and the only sensitive ones |
| `scopes()` | The scope kinds its holders use today (plan, 4.4), derived from `grant`: `ScopeKind::of_title` maps each title (`none` for Admins and the other unscoped titles, `campus` for campus staff, `zone`, `district`, `ig` and `ig_campus` for the coded lead titles), plus `ig` when `"{code} IGLead"` grants it and `none` when a capability does. The role editor offers a permission only to roles of these kinds. A test keeps `ig` exactly where `"{code} IGLead"` grants it and the meta areas at `none` |

Admin areas are split by action (plan, D2): `voucher.view`, `.create`, `.edit`, `.delete`, `.import`, `.export`, each handler asking for its own. `catalogue::BUNDLES` keeps each old coarse name (`voucher.manage`) as an editor preset that ticks every action of the area; code never checks a bundle. A bundle is exactly the actions of one area that share a `Grant`, that is the same default holders (two or more), in table order; an action granted more widely stays out (`organisation.transfer`, which the Manage Organization capability also grants). Tests keep that, and the bundles in table order. Bundles so far: `location`, `community_partner`, `task`, `ig` (`ig.admin`: review and delete; `ig.manage`: create and change status), `achievement`, `user`, `role` (verify and manage), `organisation`, `event` (the Admins' powers over every event: review, see, manage, organise for anyone), `catalog`, `company`, `mentor`, `media_content`, `career_lab`, `capability`, `error_log`, `task_report`, `voucher`, `short_link`.

`catalogue::RESOURCE_RULES` lists the rules that stay in code and narrow a permission to related records (an event's managers, a mentor's scopes, a company's staff, an intern's team). `catalogue::json()` renders the whole catalogue; [docs/roles/catalogue.json](../../roles/catalogue.json) keeps a copy that a test checks (regenerate with `MULEARN_RS_BLESS_CATALOGUE=1 cargo test -p platform --lib catalogue`). Tools read the copy, not the Rust source.

## Asking for a permission

```rust
// everywhere, or Django's 403
st.core.permissions.require(&user, Permission::LocationCreate).await?;

// whether it is held everywhere, for routes open to others too
let admin = st.core.permissions.everywhere(&user, Permission::TaskReview).await?;

// everywhere or in some interest groups, or Django's 403 when nowhere
match st.core.permissions.require_somewhere(&user, Permission::CommunityPartnerEdit).await? {
    Access::Everywhere => { … }
    Access::InIgs(ids) => { /* every IG touched must be in `ids` */ }
    Access::Nowhere => unreachable!(),
}
```

Call it first in the handler, before reading the body, so the order of refusals is Django's: a bad token (403, `statusCode: 1000`, from `AuthUser`), then a missing permission (403, `statusCode: 403`, "You do not have the required role to access this page."), then validation (400).

## Where grants come from

| Step | Rule |
|---|---|
| Rows | `user_role_link` with `verified = 1`, `is_active = 1`, no `revoked_at`, and no `expires_at` in the past (`sql::held_link!`), joined to `role.title` (Django's `verified_role_titles`). A write that brings a link back sets all four with `sql::revive_link!`, so an old expiry never survives a re-grant |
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

The grants of a capability type are cached for 60 s ([ADR 0016](../../adr/0016-sixty-second-freshness.md); Django keeps them 5 minutes) under Django's single version `:1:dynamic_access:version`, read before the rows. Django bumps it on every grant change, so a removed grant stops working at once. A missing version is created from the clock with no expiry, as Django's `cache.add(..., None)` does.

## The grant tables (`permission_grants.rs`, `permission_source.rs`, `permission_seed*.rs`)

The roles-as-data plan ([roles-as-data-plan.md](../../architecture/roles-as-data-plan.md)) moves "who holds what" from the code table into three tables of alter 2.09: `role_grant` (a role holds a permission with a scope rule), `user_grant` (a person holds one directly, with a reason and an optional expiry) and `access_audit` (every change, before and after). `role` gains `role_key`, `kind` (`access`, `label`, `system`), `scope_kind` and `is_locked`; `user_role_link` gains `expires_at` and `assigned_by`.

**Which table decides** is a setting ([configuration.md](../../architecture/configuration.md#rust-only)):

| `MULEARN_RS_ACCESS_SOURCE` | Decision |
|---|---|
| `code` (default) | The code table and the capability rows, as above. The grant tables are not read |
| `shadow` | The code decides; the grant tables are read too, and each disagreement counts `mulearn_access_shadow_mismatches_total{permission}` and logs a warning with the user id and both answers |
| `grants` | The grant tables decide. With `MULEARN_RS_ACCESS_GRANT_AREAS=voucher,location` only those areas do and the code decides the rest, so areas switch one at a time (plan, step 6) |

**Scope rules** (`ScopeRule`): `everywhere`; `assigned`, in the link's interest group (for a link without one, the group its `"{code} IGLead"` title names, matched exactly: 13 role-link writers do not set `ig_id` yet); `own_campus`, `own_zone`, `own_district`. The `own_*` rules count as everywhere at the check, and the handlers narrow to the holder's own place as they do today (plan, D10). `ScopeRule::allowed(permission, kind)` lists the rules a grant may use on a role of a scope kind: `everywhere` where the permission is held unscoped today, and the kind's own rule where it is held at that kind. The editor refuses the others.

**Folding** (`Effective::from_held`): any grant that is not `assigned` makes the permission everywhere; `assigned` grants add their groups; an assigned grant whose group cannot be found grants nothing. Unknown permission names or rules in a row are skipped with a warning, never a 500.

**Cache**: the role grant table is cached whole and each user's folded grants for 60 seconds, keyed by two versions read in one Redis call: the user's role version (bumped by `invalidate`, as above) and a global `access_grants:version`. `Permissions::grants_changed()` drops this process's caches and bumps the global version, so every process reloads on its next check; call it after writing `role_grant` rows. `invalidate(user)` also drops that user's folded grants (their links or direct grants changed). Without Redis the 60-second TTL bounds staleness, as for roles.

**`Permissions::all_access(user)`** answers every permission at once, as `access` would one by one: what `GET /me/access` returns (plan, step 4). **`effective(user)`** reads the grant tables whichever source decides: the editor's "what can this person do" view.

### The seed and the check

`mulearn-api roles seed [--dry-run]` fills the tables once from what the code grants today ([operations/roles-seed.md](../../operations/roles-seed.md)); `mulearn-api roles check` lists where they differ and exits non-zero when they do. `seed::plan` is pure:

- every role without a key gets one (`slug` of its title: lower case, other characters as one `_`, at most 60, `_2`, `_3` on a clash), a kind (`system` for the fixed titles and the coded lead titles, `access` when the code grants it anything, else `label`), its scope kind (`ScopeKind::of_title`) and `is_locked` for system roles, which the editor never renames or deletes;
- each unscoped link of a coded title gets the interest group its code names, matched exactly;
- `code_grants`: each title in a rule's `everywhere` list holds the permission with its kind's rule (`ScopeRule::for_kind`), each `"{code} IGLead"` role holds the per-group rules as `assigned`, and each capability row of a type some rule reads becomes a role or direct grant `everywhere`. Rows of the 13 types no rule reads are counted in the output and the audit row, not granted (plan, D9: the seed equals today's access).

`seed::apply` writes it all in one transaction with one `access_audit` row (`action = 'seed'`, the counts) and refuses when `role_grant` already has rows: a second run would bring back grants an Admin has since removed. It locks the roles and people it grants to (`FOR SHARE`) and skips any deleted since the read, so a delete during the seed cannot fail it on a foreign key. The rows are stamped with `SYSTEM_ADMIN_ID` when that user exists.

## Capability writes (`capability_write.rs`, `capability_kind.rs`)

`capability::kind` lists Django's 18 `ManagementType` values in its order (`kind::ALL`); a type is valid only when it matches one exactly. Grants are written only through a `Change`, which holds the caller's transaction:

```rust
let mut change = st.core.permissions.capabilities().change(pool.begin().await?, user.id());
match change.grant(Grantee::Role, kind, &role_id).await? {
    Ok(grant_id) => {}
    Err(refusal) => return Err(bad_request(refusal.text())), // nothing written
}
change.commit().await?; // then the version bump
```

| Write | Rows | Audit row (`entity_name` = the table, `entity_id` = the grant) |
|---|---|---|
| `grant(grantee, kind, target)` | INSERT: a hyphenated UUID4 `id`, `created_by` = `updated_by` = the caller, both stamps now (UTC) | `CAPABILITY_GRANT`, `new_data` `{type, role, title}` or `{type, user_id}` |
| `repoint(grantee, grant_id, target)` | UPDATE `role` or `user_id`, `updated_by`, `updated_at`; the type stays | `CAPABILITY_UPDATE`, `old_data` and `new_data` |
| `revoke(grantee, grant_id)` | DELETE | `CAPABILITY_REVOKE`, `old_data` |

A user grant's audit row names the user as its subject. The refusals (`Refusal::text`) are Django's: "Enter a valid type", "Enter a valid role" or "Enter a valid user" (no such role; no such account, or a suspended one, as Django's `User.objects`), "Dynamic Role already exists" (the same type and role, ids compared as the column's collation compares them; re-pointing a grant to the role it names included), "Invalid Dynamic Role" for a grant id that is not there. A re-point checks the new role or user before the grant id (W5-DYN-4). No new grant names `Student` or an interest group's member label, and no grant is re-pointed to one (W5-DYN-1, owner default A-Q4): "'<title>' is held by every learner and cannot hold a capability." Existing grants keep working. `role_refusal` runs the same role checks without a lock, for a handler that reports every field's error at once.

Neither table has a unique key on the type and the role or user, so each write locks before it looks (W5-DYN-5): a grant locks the role's row, or the user's and the caller's rows in id order ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)); a re-point and a revoke lock the grant's row (`FOR UPDATE OF d`, never the role), then the new role or user. At READ COMMITTED ([ADR 0034](../../adr/0034-read-committed-like-django.md)) the duplicate check after the lock sees the previous writer's commit, so of two Admins granting the same thing, the second gets "already exists".

`Change::commit` commits, then, if anything was written, calls `Capabilities::invalidate`: the local caches are dropped and Django's `dynamic_access:version` is bumped, so a grant or revoke counts at once in both systems. A change dropped without a commit rolls back and bumps nothing; a change whose writes were all refused bumps nothing either. `invalidate` stays public for writes that change role titles (`roles` crate).

## Adding a permission

1. Add a variant to `Permission`, append it to `Permission::ALL` and its `Rule` to `RULES` at the same position, with a label and its `Grant`. An action of an existing area reuses the area's `Grant` constant and joins its bundle in `catalogue::BUNDLES`.
2. Add the row to the `Permissions` table in `docs/roles/permission-matrix.md` (the unit test prints the expected row), and regenerate `docs/roles/catalogue.json`.
3. Add the routes to part 1 of the matrix.

## Tests

- `permission_tests.rs`: table order and names, data roles, exact matching, Django's cache keys, the documented table.
- `permission_catalogue_tests.rs`: the committed `catalogue.json`, labels, the sensitive meta areas, scope kinds, bundles (the actions of an area sharing a grant, in table order), resource rules that point at real code.
- `crates/server/tests/api/permissions.rs`: verified and active links only, scoped IG access with exact codes, the cross-system version bump, a `discord.moderate` capability that counts as soon as its grant commits, all on probe routes against `mu_test` and Redis.
- `capability_tests.rs`: the 18 types, the refusal texts, which roles are learner roles, the audit data.
- `permission_grants_tests.rs`, `permission_source_tests.rs`, `permission_seed_tests.rs`: scope rules and what each kind allows, the fold, the source setting and its refusals, the held grants (title-code fallback included), the seed plan (keys, kinds, locks, link groups, unread types) and the differences.
- `crates/server/tests/api/access/`: per-action decisions from the tables, expired links and direct grants, areas switched one at a time, code and shadow sources ignoring the tables, the shadow counter, assigned grants by link group and by title code; the seed and check commands end to end, and a role deleted between the seed's read and its write.
- `crates/server/tests/api/capabilities/`: grant, re-point and revoke rows and audit rows, every refusal in Django's order, the version bump after a commit only, and two writers of the same grant queueing (the second refused).
