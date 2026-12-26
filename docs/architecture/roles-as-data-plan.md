# Roles and permissions as data: the plan

- Status: draft for the owner's review, 2026-12-26. Nothing here is built.
- Binds: [ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md) (its "later" constraints), and the owner's rulings on role verification of 2026-12-06 (Track 2: per-action grants).
- Readers: the owner, who decides the open questions in [section 10](#10-decisions-for-the-owner); then whoever builds it.

## 1. What the owner asked for

> "A way to move away from these hard-coded roles and their permissions: the dashboard creates roles and assigns responsibilities through the UI. It is complex; be careful designing it." (owner, 2026-12-17)

When it is done:
- An Admin creates a role in the dashboard and chooses what it may do, area by area and action by action, and where (everywhere, one interest group, one campus, one zone or district).
- The Admin gives the role to people, or gives one person one permission, without a deploy.
- On the day it switches on, nobody gains or loses anything.
- Every change is audited, can be previewed before it is saved, and can be undone.
- Nobody can give themselves, or anyone else, more than they hold.

## 2. Where we start

**Django** decides access in four ways (ADR 0021 counts them):
- **Role titles in decorators:** 304 uses of `role_required` with 24 fixed titles, and 54 more checks in view bodies.
- **Capabilities:** 42 uses of `capability_required`, on 5 of the 18 management types. A capability is granted to a role (`dynamic_role`) or a person (`dynamic_user`).
- **Scope inside titles:** `"<ig> IGLead"`, `"<ig> CampusIGLead"`, `"<ig> CampusIGCoLead"`.
- **Scope from data:** a campus lead's own college, and a zonal or district lead's location.

**The Rust port** already applies ADR 0021's interim rule everywhere:
- **Permissions:** handlers ask for one of 49 named permissions (`platform::permission::Permission`), never a role title. There are 178 `require` calls, 4 `require_somewhere` and 3 `access`.
- **One table** (`RULES`) says what grants each permission today:
  - role titles;
  - 3 per-IG-lead rules;
  - 4 rules that also accept a capability: achievements, Discord moderation, and push twice.
- **Grants** come from verified, active, unrevoked role links in the database. They are cached for 60 s per user, under a version key in Redis shared with Django.
- **Scope narrowing** in 27 files: they still read the role set directly (34 call sites) to narrow by campus, event tier, team or company, or to read a data role.
- **Data roles:** `Student` and the interest group member labels never grant a permission.

**The schema** (MySQL, as on dev):

| Table | Columns that matter |
|---|---|
| `role` | `id`, `title` (unique), `description`, `is_execom_role` |
| `user_role_link` | `user_id`, `role_id`, `verified`, `is_active`, `is_primary`, `revoked_at`, `revoked_by`, `ig_id` (already a scope column) |
| `dynamic_role` | `type` (a management type), `role` |
| `dynamic_user` | `type`, `user_id` |

**The clients:**
- **Dashboard:** decides route access from the role titles in user info (`src/lib/auth/route-access.ts`, 40 files). Its menus accept a capability or a role. It already has the `dynamic-type` and `manage-roles` pages.
- **App:** chooses workspaces from roles too.
- **Token:** the roles claim is never trusted by the backend and is not used for access.

## 3. Rules this design must keep

From ADR 0021:
1. **The permission catalogue stays in code.** Each permission is enforced by code. Admins choose from the catalogue and cannot invent a permission.
2. **Grants are data.** Extend `dynamic_role` and `dynamic_user`; do not build a parallel system.
3. **No escalation.** An editor grants only what they hold, at most as widely as they hold it. Managing roles is a permission of its own. System roles cannot be deleted or emptied. The last holder of role management cannot remove it from themselves.
4. **Everything is audited:** who, when, and the grant before and after, visible in the dashboard.
5. **No scope inside titles.** `"<ig> IGLead"` becomes a role plus a scope on the link.
6. **Roles have a stable key.** A rename changes neither access nor boards.
7. **Decisions are cached per user** and invalidated on change.
8. **The switch is proven before it happens:** first data generated from the code table, then a parity run. The switch itself is a data change plus one function.
9. **Schema changes** go to db-scripts, branch `rust-migration`, as numbered alters.

From the owner's role-verification rulings (2026-12-06, Track 2):

10. **Per-action grants** (view, create, edit, delete, plus named actions where those do not fit), per admin area, to a role or to one person by μID.
11. **Legacy capability rows** map to their area's actions: to the set they allow today, not to "everything".
12. **Today's access is granted during the switch.** Lookup lists stay open. Menus read what the backend publishes.
13. **The backend is the only authority.** Clients render what it says.
14. **Shadow mode per area,** and a census of role links before any verified-only switch.
15. **The meta areas stay Admin-only:** role, capability and user management, and role verification. Each of them can make someone an Admin.
16. **One module writes role links** (the appointment helper). Rank counts verified roles only.

## 4. The model

### 4.1 Permissions: a catalogue in code

Each entry in the catalogue has:
- a stable name, `area.action` (`voucher.create`, `event.review`);
- the area and a label for the editor;
- the scope kinds it accepts ([4.4](#44-scope));
- a `sensitive` flag: whether it can be used to grant access. Only holders of `access.admin` may grant a sensitive permission.

The 49 permissions split by action where the owner asked for it (rule 10). For example, `voucher.manage` becomes `voucher.view`, `.create`, `.edit`, `.delete`, `.import` and `.export`. Handlers change mechanically: each picks its action. The default grants give every action of an area to whoever holds the area today, so nothing changes.

Workspaces (`mentor.workspace`, `enabler.workspace`, `intern.self`) stay one permission each. What a mentor or intern acts on is decided by their own records, not by a grant (4.5).

The coarse names live on as **bundles**: presets in the editor ("Voucher admin" ticks every voucher action).

### 4.2 Roles: data with a stable key

`role` gains these columns:
- `key`, a stable slug, unique and never edited;
- `kind`, one of:
  - `access`: grants permissions;
  - `label`: data only, such as Student, interest group member labels and execom titles;
  - `system`: Admins, and the roles code refers to by key;
- `scope_kind`, the scope its holders get ([4.4](#44-scope));
- `is_locked`, for system and data roles: they cannot be deleted, and their key and kind cannot change.

The title becomes a display name that can be edited. Code, boards and ranks use the key.

### 4.3 Grants: `dynamic_role` and `dynamic_user`, extended

| Table | Today | After |
|---|---|---|
| `dynamic_role` | `type` = management type, `role` | `type` = a catalogue permission name; adds `scope_rule` |
| `dynamic_user` | `type`, `user_id` | the same, plus `scope_rule`, `scope_id`, `expires_at` and `reason` (a direct grant says why and may expire) |

`scope_rule` is one of:
- `everywhere`;
- `assigned`: the scope stored on the user's role link;
- `own_campus`, `own_zone`, `own_district`, `own_company`: derived from the holder's own verified organisation link and its location, as Django does for campus, zonal, district and company leads today.

The 18 management types become the catalogue entries they stand for. For example, `Karma Voucher` becomes the six `voucher.*` actions. The 13 types no check reads today each need a decision ([10](#10-decisions-for-the-owner), D9).

### 4.4 Scope

A scope is a set of dimensions: interest group, campus (organisation), zone and district. A role declares which dimensions its links must carry (`scope_kind`):

| `scope_kind` | Link carries | Today's equivalent |
|---|---|---|
| `none` | nothing | Admins, Associate, Fellow, Tech Team |
| `ig` | `ig_id` (exists) | `"<ig> IGLead"` |
| `ig_campus` | `ig_id`, plus the holder's own campus | `"<ig> CampusIGLead"`, `"<ig> CampusIGCoLead"` |
| `campus`, `zone`, `district` | `organization_id`, `zone_id`, `district_id` (new) | campus staff, zonal and district leads (derived today) |

`user_role_link` gains `organization_id`, `zone_id`, `district_id`, `expires_at` and `assigned_by`. A check constraint and the appointment helper keep each link's columns equal to its role's `scope_kind`.

The decision a handler gets generalises today's `Access`:
- `Everywhere`;
- `Within(ScopeSet)`, with the IG, campus, zone and district ids;
- `Nowhere`.

Handlers already ask `require_somewhere` or `access` where a scope applies. They read the set instead of role titles.

### 4.5 What stays in code

Some rules depend on owning a record, not on a grant:
- an event's owners and co-owners;
- an intern lead's own team;
- a mentor's active grants (`mentors::scopes`);
- a company's verified staff;
- one's own profile.

They stay as **resource rules** in their module, listed in the catalogue so the editor can explain them. They are not editable. Making them editable would let a grant reach records the person has no relation to.

### 4.6 The decision

effective(user) = every grant of every role the user holds through a verified, active, unrevoked and unexpired link, resolved to concrete scopes, plus the user's unexpired direct grants. A grant to a `label` role is refused at write time.

Caching:
- **Per user:** the effective set for 60 s, under today's per-user version key. A change to someone's links bumps their version, as now.
- **Grant table:** cached process-wide under a global grants version. Editing a role bumps it once instead of bumping every holder.
- **Cost:** one query per user per minute plus one per grant change. Today it is one query per user per minute.

## 5. Safety

- **No escalation, checked on the server.** A grant or assignment is refused unless the editor holds every permission involved, at a scope covering the one granted. Sensitive permissions need `access.admin`. Property tests generate random editors and grants and check that no sequence of allowed edits gives anyone more than its editor holds.
- **Locked roles:**
  - Admins and the data roles cannot be deleted, renamed by key or emptied.
  - The last holder of `role.manage` cannot drop it.
  - The last Admin cannot be removed.
- **Impact preview:** before saving, the editor shows who gains and who loses each permission. A change that removes access from more than 20 people needs a typed confirmation.
- **Audit:**
  - every change writes an `access_audit` row in the same transaction: actor, time, target, and JSON of the grant before and after;
  - the dashboard lists and filters these rows;
  - an undo applies the inverse change, itself audited.
- **Break glass:** `mulearn-api admin grant-admin <muid>` on the server restores an Admin when the dashboard can no longer do it, and writes an audit row.
- **The token still decides nothing.** Clients get the decision from the server ([6](#6-clients)).

## 6. Clients

- **New endpoint** `GET /api/v1/me/access` returns:
  - the caller's permission names with their scopes;
  - the resource rules that apply (mentor, intern, company);
  - the grants version.
- **Dashboard:** its route map and menus check permission names instead of role titles. One release keeps both: `user-info` still returns roles and capabilities until the dashboard and the app have moved.
- **App:** chooses workspaces from the same answer. Users hold several roles at once, so each workspace is decided on its own.
- **Bot and authserver:** unchanged. The token's roles claim stays for display only.

## 7. The editor (dashboard)

- **Roles:** a list with key, kind, scope and holder count.
- **Role page:**
  - title and description;
  - permissions grouped by area: per-action checkboxes and bundles, with a scope rule per area;
  - impact preview, holders and history.
- **People:**
  - give a role to a μID, with the scope value (which IG, campus, zone or district), an expiry and a reason;
  - links that need verification keep today's flow.
- **Direct grants:** today's `dynamic-type` page, grown to per-action grants with expiry and reason.
- **Audit log:** filter by person, role, area and date; undo.
- **"What can this person do":** a read-only view of anyone's effective access, for support.

## 8. Getting there

Each step ships on its own and is verified like a migration sub-wave: tests for every function, hand mutants, parity on database copies, and its own commit.

| Step | What | Done when |
|---|---|---|
| R0 | **Preconditions:** every role-checked route served by Rust; the role-verification Track 1 rules and their prerequisites in place; a census of role links (assigned but never verified, per role). | The census is reviewed by the owner. |
| R1 | **Catalogue split** in code: per-action permissions, bundles, `sensitive`, scope kinds and the resource rules listed. Default grants equal today's. No schema change. | Parity: 0 differences on every wave's areas. |
| R2 | **Schema** (db-scripts alters): role columns, link scope columns, `dynamic_*` columns, `access_audit`. Seed generated from the code table by a `mulearn-api roles seed` command. Title-scoped roles converted to role + scope, with the titles kept. | Seeded data is equal to the code table, by a test that reads both. |
| R3 | **Shadow mode:** every check decides both ways; differences counted per area (metric and log) and answered from the code table. A parity harness walks every permission × role × scope fixture. | Zero differences for 7 days. |
| R4 | **Switch** per area: `MULEARN_RS_GRANTS_FROM_DB=area,…`. The code table stays as the fallback for one release, then goes. | Every area on, a release later. |
| R5 | **Editor**, read-only first, then editing for Admins only; the audit log and undo. | The owner's walk-through. |
| R6 | **Clients** move to `/me/access`. | The dashboard and the app read no role titles. |
| R7 | **Retire title-encoded roles** once nothing reads them; boards and ranks read keys. | No `"<ig> IGLead"` reader left. |

R1 to R4 change no behaviour. R5 is the first step a user sees.

## 9. Risks and what answers them

| Risk | Answer |
|---|---|
| An editor locks everyone out | Locked roles, the last-holder rules, and the break-glass command |
| A grant widens access by mistake | Impact preview, audit, undo; sensitive permissions are Admin-only |
| The derived scopes (own campus, zone) change meaning | They keep today's derivation; parity in R3 compares them |
| Title-scoped roles convert wrongly | The conversion keeps the titles, and R3's walk covers every IG and campus |
| Clients drift from the server | One source (`/me/access`); the old fields stay one release |
| Stale decisions after an edit | The grants version is bumped in the same transaction; at most one 60 s cache window, as today |
| Load | One query per user per minute, as today; the grant table is in memory |

## 10. Decisions for the owner

Each has a recommendation.

| # | Question | Recommendation |
|---|---|---|
| D1 | Start only after Django serves no role-checked route? | Yes. Two deciders during the build would double R3. |
| D2 | Per-action grants for every area, or for admin areas only? | Admin areas only; workspaces stay one permission each. |
| D3 | Who edits roles at launch? | Admins only; delegation per area later. |
| D4 | Does granting a sensitive permission need a second Admin? | No: audit, an alert to the Admins, and undo, as the owner ruled against four-eyes approval for nominations. |
| D5 | May Admins create new scoped roles (a "Zonal Events Lead")? | Yes, with the scope kinds of 4.4 only. |
| D6 | Keep per-person direct grants? | Yes, with a required reason and an optional expiry. |
| D7 | Expiry on role links (intern tenures, event teams)? | Yes, optional. |
| D8 | Execom titles (`is_execom_role`): labels or access? | Labels; they grant nothing today. |
| D9 | The 13 management types no check reads (Campus, Hackathon, User Management, Task Management, Interest Group, College Levels, Karma Voucher, Error Log, Dynamic Type, Manage Roles, Manage Locations, Channels, Url Shortener): map each to its area's actions, or drop it? | Map the 9 whose area exists to their actions (legacy set only); drop Hackathon (retired, ADR 0035); keep the meta ones (Dynamic Type, Manage Roles, User Management) Admin-only. |
| D10 | Do campus, zonal and district scopes stay derived from the holder's own college, or become explicit on the link? | Derived, as today; explicit links only for new roles that ask for them. |
| D11 | Discord role sync from these roles? | Out of scope for this plan. |

## 11. What does not change

- Handlers ask for permissions by name, as they do now.
- Unverified links grant nothing; verification keeps its flow.
- The token's roles never decide access.
- The boards and ranks count the same people.
