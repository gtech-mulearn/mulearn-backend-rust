# 0021. Check named permissions, not role titles; make roles and permissions editable after the migration

- Status: the interim rule is Accepted and applies from wave 1. The editable-roles system is Accepted (owner, 2026-12-27): every module is migrated, Rust replaces Django, and the owner accepted the decisions of [roles-as-data-plan.md](../architecture/roles-as-data-plan.md).
- Date: 2026-12-17
- Deciders: product owner, migration lead

## Context

The owner wants to move away from hard-coded roles: admins should create roles in the dashboard and choose what each can do. The owner also said this is complex, must be designed carefully, and should be built after the whole backend is migrated.

How Django decides access today (backend `dev`, 2026-12-17):

| Mechanism | Where | Count |
|---|---|---|
| `@role_required([...])` with fixed titles from `RoleType` (24 titles) | `utils/permission.py:564-608` | 304 uses in 51 files |
| `RoleType.X.value in roles` inside view bodies | views | 54 |
| `@capability_required(ManagementType.X)`: verified Admins plus any user or verified role assigned in `dynamic_user` / `dynamic_role` | `utils/permission.py:905-965` | 42 uses, of only 5 of the 18 management types |
| Scope written into a role title: `"<ig> IGLead"`, `"<ig> CampusIGLead"`, `"<ig> CampusIGCoLead"` | `utils/types.py:55-65` | 34 uses |
| Scope from data: a campus lead's own college (organisation links), zonal and district leads by location | views | many, not centralised |

The dashboard already has a partial UI for the third mechanism: the `dynamic-type` and `manage-roles` pages, backed by `api/v1/dashboard/dynamic-management/`.

Role titles also carry meaning as data, apart from access:
- the student board counts users with a `Student` link;
- profile ranks depend on `Mentor` and `Enabler` links;
- interest-group member labels are roles named after the group (B23).

Renaming or deleting such a role in an editor would silently change boards and ranks.

Wave 0 has no role-based access checks: every route is either public or login-only ([ADR 0005](0005-deny-by-default-auth-extractor.md)). Wave 1 brings the first ones: Admin location writes, and community-partner writes by Admins, Associates and IG Leads. If those are ported as role-title checks, every later wave adds more, and the editable-roles system would mean rewriting each handler again.

## Decision

### Now, in every wave: name the permission, map roles to it in one place

1. **Handlers ask for a permission, never a role title.** A permission is a stable name `module.action`, for example `location.write` or `community_partner.write` (since split by action in step 2 of the [roles-as-data plan](../architecture/roles-as-data-plan.md): `location.create`, `community_partner.edit`). A handler states the permission it needs and, where it applies, the scope it acts on.
2. **One table in `platform` maps each permission to what grants it today:** role titles and management types, copied from Django's decorators for that route, with a reference to the Django line. Grants are read from verified, active role links in the database, never from the roles listed in the token.
3. **Scopes are explicit types:** global, one interest group, one campus, one zone or district. The rule that decides "this user leads this group" sits next to the permission, not inside handlers.
4. **Data roles are listed separately** (`Student`, `Mentor`, interest-group member labels) and are never used as permissions. *Amended 2026-12-25 (wave 3):* `Enabler` was on this list, but Django gates the enabler workspace and the campus staff pages on it, so it now grants `enabler.workspace` and `campus.read` and nothing else. *Amended 2026-12-25 (wave 4b):* `Mentor` was on this list too, but Django gates the whole mentor workspace on it, so it now grants `mentor.workspace` and nothing else. What a mentor may act on (an interest group, a campus, a company) comes from one place, `mentors::scopes`: the active grants of their approved applications.
5. **The permission matrix in `docs/roles/` is checked against the table**, so the two cannot drift.

This changes no behaviour. It decides only where the rule is written.

### Later, after the last module: roles and permissions become data

These constraints bind the future design. They are not the design itself, which needs its own review:

- **The permission catalogue stays in code.** Each permission is enforced by code, so admins choose from the catalogue and cannot invent one. The database holds grants: role → permission, with a scope kind.
- **Extend `dynamic_role` / `dynamic_user`, do not build a parallel system.** The management types become catalogue entries (13 of the 18 are checked nowhere today and need an owner decision each), and the dashboard's existing pages grow into the editor. *Amended 2026-12-27:* with Rust the only backend, new tables `role_grant` and `user_grant` replace the two; their rows are migrated and the old tables dropped after the switch, so there is still one system (plan decision D12).
- **No escalation.** An editor can grant only permissions they hold themselves. Managing roles is a permission of its own. System roles (Admins, and the data roles above) cannot be deleted or emptied. The last holder of role management cannot remove it from themselves.
- **Every change is audited:** who, when, and the grant before and after, visible in the dashboard.
- **Scoped roles stop being encoded in titles.** `"<ig> IGLead"` becomes a role plus a scope on the user's role link.
- **Roles are referenced by a stable key, not their title**, so a rename changes no access and no board.
- **Decisions are cached per user and invalidated on change.** Django already caches verified roles for 60 s with a per-user version.
- **The switch-over is proven before it happens.** The first data is generated from the code table. A parity run compares the old and new decision for every route, role and scope, and the switch is a data change plus one function, not a handler rewrite. *Amended 2026-12-27:* with Rust the only backend, the comparison is Rust against Rust: the previous build against the new one for code steps, and shadow mode (code table against database grants) before the switch.
- **Schema changes go to db-scripts**, branch `rust-migration` (from `main`), as numbered alter scripts.

## Consequences

- Wave 1 adds `platform::permission` with its first permissions. Every later wave adds to the same table.
- The later system replaces where grants come from, not how handlers ask, so it touches the table and the editor rather than every handler.
- Checks read the database (cached), so a role removed in the dashboard takes effect within the cache window, as in Django.
- The verification workflow (unverified role links grant nothing) is unchanged.

## Alternatives considered

- **Port `@role_required` as it is.** It is the fastest per route, but leaves role titles in hundreds of handlers that the editable-roles system would have to rewrite.
- **Build the editable-roles system now.** The owner placed it after the migration. It also needs schema changes and dashboard work while routes are still moving, and its parity run needs every route on one side first.
- **Trust the roles in the token.** They are set at login and can be stale or wrong; Django already moved its checks to verified database links.
