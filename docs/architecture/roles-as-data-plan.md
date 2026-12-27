# Roles and permissions as data: the plan

- Status: **decided**, 2026-12-27. The owner accepted every recommendation in [section 10](#10-decisions) and is replacing Django with Rust: the plan assumes Rust is the only backend, so it no longer waits for a cutover. Building starts with step 1 of [section 8](#8-getting-there).
- Binds: [ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md) (its "later" constraints), and the owner's rulings on role verification of 2026-12-06 (Track 2: per-action grants).
- Readers: whoever builds it, and the owner, who decided [section 10](#10-decisions).

## 1. What the owner asked for

> "A way to move away from these hard-coded roles and their permissions: the dashboard creates roles and assigns responsibilities through the UI. It is complex; be careful designing it." (owner, 2026-12-17)

When it is done:
- An Admin creates a role in the dashboard and chooses what it may do, area by area and action by action, and where (everywhere, one interest group, one campus, one zone or district).
- The Admin gives the role to people, or gives one person one permission, without a deploy.
- On the day it switches on, nobody gains or loses anything.
- Every change is audited, can be previewed before it is saved, and can be undone.
- Nobody can give themselves, or anyone else, more than they hold.

## 2. Where we start

**Django**, which Rust replaces, decided access in four ways (ADR 0021 counts them). The Rust port keeps the same decisions:
- **Role titles in decorators:** 304 uses of `role_required` with 24 fixed titles, and 54 more checks in view bodies.
- **Capabilities:** 42 uses of `capability_required`, on 5 of the 18 management types. A capability is granted to a role (`dynamic_role`) or a person (`dynamic_user`).
- **Scope inside titles:** `"<ig> IGLead"`, `"<ig> CampusIGLead"`, `"<ig> CampusIGCoLead"`.
- **Scope from data:** a campus lead's own college, and a zonal or district lead's location.

**The Rust port** already applies ADR 0021's interim rule everywhere:
- **Permissions:** handlers ask for one of 49 named permissions (`platform::permission::Permission`; 120 after step 2 split the admin areas (D2) and gave every Admin title check its action), never a role title. There are 179 `require` calls and 4 `require_somewhere` (count of 2026-12-27).
- **One table** (`RULES`) says what grants each permission today:
  - role titles;
  - 3 per-IG-lead rules;
  - 4 rules that also accept a capability: achievements, Discord moderation, and push twice.
- **Grants** come from verified, active, unrevoked role links in the database. They are cached for 60 s per user, under a version key in Redis shared with Django.
- **Scope narrowing** in 28 files: they still read the role set directly (35 call sites) to narrow by campus, event tier, team or company, or to read a data role.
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
- **Token:** the authserver puts role titles in a claim (3 files). The backend never trusts it and it decides no access.
- **Discord bot (aaronchettan):** reads `role` and `user_role_link` directly in 22 files (ranks, suspensions, role queries, webhooks). A renamed or retired title must be changed there too.
- **App:** reads roles in 39 files.

## 3. Rules this design must keep

From ADR 0021:
1. **The permission catalogue stays in code.** Each permission is enforced by code. Admins choose from the catalogue and cannot invent a permission.
2. **Grants are data, in one system.** *Amended 2026-12-27:* with Rust the only backend, two new tables replace `dynamic_role` and `dynamic_user` instead of stretching them ([4.3](#43-grants-two-tables)). Their rows are migrated and the old tables dropped, so there is never a second system in use.
3. **No escalation.** An editor grants only what they hold, at most as widely as they hold it. Managing roles is a permission of its own. System roles cannot be deleted or emptied. The last holder of role management cannot remove it from themselves.
4. **Everything is audited:** who, when, and the grant before and after, visible in the dashboard.
5. **No scope inside titles.** `"<ig> IGLead"` becomes a role plus a scope on the link.
6. **Roles have a stable key.** A rename changes neither access nor boards.
7. **Decisions are cached per user** and invalidated on change.
8. **The switch is proven before it happens:** first data generated from the code table, then shadow mode, which decides every check both ways in production. Each code step is proven by a parity run of the previous Rust build against the new one. The switch itself is a setting plus one function.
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

### 4.3 Grants: two tables

Django's `dynamic_role` (management type → role) and `dynamic_user` (management type → user) hold 18 coarse types and no scope. With Rust the only backend they are replaced, not stretched (D12):

| Table | Columns |
|---|---|
| `role_grant` | `id`, `role_id`, `permission` (a catalogue name), `scope_rule`, `created_by`, `created_at` |
| `user_grant` | `id`, `user_id`, `permission`, `scope_rule`, `ig_id` (for `assigned`), `reason` (required), `expires_at` (optional), `created_by`, `created_at` |

Step 3 migrates every `dynamic_role` and `dynamic_user` row into them, each management type as its area's legacy actions (D9). The old tables are dropped a release after the switch.

As built, the seed copies only the rows of types some check reads today, so the seeded tables decide exactly as the code does (step 3's exit test, and step 5's zero differences). Rows of the 13 unread types grant nothing today; the seed counts them per type in its output and its audit row instead of granting them, and the Admins grant their actions in the editor (step 9) where they still want them. Dynamic Type, Manage Roles and User Management stay Admin-only either way (D9).

`scope_rule` is one of:
- `everywhere`;
- `assigned`: the scope stored on the user's role link;
- `own_campus`, `own_zone`, `own_district`: derived from the holder's own verified organisation link and its location, as Django does for campus, zonal and district leads today. Company staff stay a resource rule in code (4.5), so alter 2.09 has no `own_company`.

The 18 management types become the catalogue entries they stand for. For example, `Karma Voucher` becomes the six `voucher.*` actions. The 13 types no check reads today follow D9.

### 4.4 Scope

A scope is a set of dimensions: interest group, campus (organisation), zone and district. A role declares which dimensions its links must carry (`scope_kind`):

| `scope_kind` | Link carries | Today's equivalent |
|---|---|---|
| `none` | nothing | Admins, Associate, Fellow, Tech Team |
| `ig` | `ig_id` (exists) | `"<ig> IGLead"` |
| `ig_campus` | `ig_id`, plus the holder's own campus | `"<ig> CampusIGLead"`, `"<ig> CampusIGCoLead"` |
| `campus`, `zone`, `district` | `organization_id`, `zone_id`, `district_id` (new) | campus staff, zonal and district leads (derived today) |

`user_role_link` gains `organization_id`, `zone_id`, `district_id`, `expires_at` and `assigned_by`. A check constraint and the appointment helper keep each link's columns equal to its role's `scope_kind`.

As built, alter 2.09 adds `expires_at` and `assigned_by` only. D10 keeps campus, zonal and district scopes derived, so no role needs the three location columns yet; they come with the first new role that asks for an explicit place (D5).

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
- **Per user:** the effective set for 60 s, under today's per-user version key in Redis. A change to someone's links bumps their version, as now. Nothing outside Rust reads that key any more, so its format is free to change.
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
- **Dashboard:** its route map and menus check permission names instead of role titles. They must move before editing goes live (step 9), or holders of a new role would see no menus. One release keeps both: `user-info` still returns roles and capabilities until the dashboard and the app have moved; the app's minimum-version prompt then retires old app builds.
- **App:** chooses workspaces from the same answer. Users hold several roles at once, so each workspace is decided on its own.
- **Bot and authserver:** unchanged until step 10. The token's roles claim stays for display only.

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

Each step ships on its own and is verified like a migration sub-wave: tests for every function, hand mutants, the gate, and its own commit. Code steps are proven by a parity run of the previous Rust build against the new one, on copies of the data.

| Step | What | Done when |
|---|---|---|
| 1 | **Census:** role links per role (verified, unverified, revoked, title-scoped), and every reader of role titles in the bot, the app and the authserver. Read-only, on a copy of the data. | The census is in `docs/roles/` and reviewed. Done on the dev clone ([census-2026-12-27.md](../roles/census-2026-12-27.md)); run again on a production copy before step 3. |
| 2 | **Catalogue split** in code: per-action permissions for the admin areas (D2), bundles, `sensitive`, scope kinds, and the resource rules listed. Default grants equal today's. No schema change. | Parity of the previous build against the new one: 0 differences on every wave. In progress: labels, shared area grants, `sensitive`, resource rules and [catalogue.json](../roles/catalogue.json) are in (5706bb5); locations, community partners, tasks, achievements, organisations (with `organisation.transfer` for the Manage Organization capability), catalog, companies, mentors, media content, career lab, error logs, task reports, vouchers and short links are split (82b25bc and after), with their bundles; task review and history ask `task.review` and `task.view_history`, and the events dashboard `event.view_any`, `event.manage_any`, `event.organise_as_mulearn`, `event.organise_any` and `event.review`, instead of reading the Admins title; users, capabilities and interest groups are split, with `account.lookup` for LC Reports (d45c27c); every rule names the scope kinds its holders use (`scopes` in catalogue.json). **Done.** Parity of 95a0edb against the new build (2026-12-27, seeds 1 and 2, every wave): 9996 MATCH, 77 INTENDED, and 121 differences, each one noise of a build-against-build run ([parity.md](../operations/parity.md#build-against-build)): ids of rows the run makes, and lists sorted by them; the fakes, which tell the sides apart by the caller, filing both builds' calls under one side; the baseline's own job queue. No route changed its status or its refusal. |
| 3 | **Schema** (db-scripts alters, branch `rust-migration`): role `key`, `kind`, `scope_kind`, `is_locked`; link scope columns, `expires_at`, `assigned_by`; `role_grant`, `user_grant`, `access_audit`. A `mulearn-api roles seed` command fills the grants from the code table and migrates `dynamic_role` and `dynamic_user`; title-scoped roles become role plus scope, keeping their titles. Needs the role-verification Track 1 rules in place first. | A test reads both and finds the seeded grants equal to the code table. Per-action API tests: a role granted one action of a split area reaches its routes and is refused on the area's others (until grants are data, every action of an area has the same holders, so which action a handler asks for cannot be observed). Built: alter 2.09 (db-scripts `rust-migration`, link scope columns deferred, see 4.4); `mulearn-api roles seed [--dry-run]` and `roles check` ([roles-seed.md](../operations/roles-seed.md)); keys from titles, kind `system` (locked: the fixed and coded titles), `access` or `label`; unscoped coded links get their group; the decision source setting and per-area switch for steps 5 and 6. The API tests seed `mu_test`, check it against the plan, and decide per action from the tables. |
| 4 | **`GET /api/v1/me/access`** ([6](#6-clients)). | API tests for every persona of the e2e test. Built with `access.view` and `access.edit` ([roles-editor-api.md](roles-editor-api.md)); the persona checks run in the browser test. |
| 5 | **Shadow mode** in production: every check decides from the code table and from the database, logs and counts any difference per area, and answers from the code table. | Zero differences for 7 days. The setting is built with step 3 (`MULEARN_RS_ACCESS_SOURCE=shadow`, counter `mulearn_access_shadow_mismatches_total{permission}`); the 7 days wait for production. |
| 6 | **Switch** per area: `MULEARN_RS_ACCESS_SOURCE=grants` with `MULEARN_RS_ACCESS_GRANT_AREAS=area,…` ([roles-seed.md](../operations/roles-seed.md)). The code table stays as the fallback for one release, then goes; `dynamic_role` and `dynamic_user` are dropped. | Every area on, a release later. |
| 7 | **Clients** move to `/me/access`: the dashboard's route map and menus, then the app's workspaces. | The dashboard and the app read no role titles. |
| 8 | **Editor, read-only:** roles, holders, "what can this person do", the audit log. | The owner's walk-through. Built ([roles-editor-api.md](roles-editor-api.md)); the dashboard's Access screens are on its `rust-migration` branch. |
| 9 | **Editor, editing** for Admins (D3): roles, grants, assignments, impact preview, audit, undo, the no-escalation checks with property tests, and the break-glass command. | The owner's walk-through; the property tests pass. Built, except `roles sync` and the break-glass command; the guards are tested by API and burst tests (no escalation, last holder, own access, undo). Open: nothing takes a Discord role away when a link's end date passes (ACC-6); the reads that decide or display access ignore expired links, and a sweeper job that tells the bot is still to come. |
| 10 | **Retire title-encoded roles** once nothing reads them: the bot, the app and the authserver read keys and scopes; boards and ranks read keys. | No `"<ig> IGLead"` reader left. |

Steps 1 to 7 change nothing a user sees. Steps 8 and 9 are what users get.

### What the census found (dev clone, 2026-12-27)

`tools/roles_census.py` made [census-2026-12-27.md](../roles/census-2026-12-27.md). The dev clone shows the shape, not production numbers:

- **57 roles.** 24 fixed (every title the code names has a row), 31 title-scoped (23 `IGLead`, 2 `CampusIGLead`, 1 `CampusIGCoLead`, 5 `ClusterIGLead`), and 2 interest-group member labels. None is unclassified.
- **351 links.** 343 grant; 8 wait for verification, all Mentor. None is revoked or inactive. There are no duplicates and no orphans.
- **No link carries `ig_id`.** A title-scoped role's scope lives only in its title, so step 3 takes the scope from the prefix. 30 of the 31 prefixes match a group code or a cluster. `others ClusterIGLead` matches no category; it has no links, but step 3 must drop it or map it.
- **`dynamic_role` and `dynamic_user` are empty here.** This data does not exercise the capability migration in step 3; the production census must.
- **9 fixed titles grant nothing in the table:** Appraiser, Bot Dev, Campus Activation Team, Discord Moderator, Ex Official, Mulearner, Pre Member, Student and Suspended. They label people, or other code reads them: the bot lists them in `utils/types.py`, and Rust names Student in org links. In step 3 they become kind `label`.
- **Several roles at once.** 26 people hold an access role. 7 of them hold more than one, and one holds 10.
- **Rust decides outside the table in 28 files** that call `.roles(` themselves, most of them in the events dashboard (organizer, review, manage). Two capability checks also sat outside the table: LC Reports in `accounts` lookups (now `account.lookup`) and Manage Organization in the `orgs` merge (now `organisation.transfer`), both table rules. This is the inventory for step 2.
- **Clients.** The bot reads `user_role_link` itself in 7 files. The authserver reads it in 3 files, for the token's roles claim. The dashboard keeps titles in `src/lib/auth/` (`roles.ts`, `route-access.ts`, `permissions.ts`) and `src/proxy.ts`. The app keeps them in `lib/core/session/` (`role_titles.dart`, `workspace_access.dart`). Most other matches are screen labels, which step 7 checks one by one.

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

## 10. Decisions

The owner accepted every recommendation on 2026-12-27.

| # | Question | Decided |
|---|---|---|
| D1 | Start only after Django serves no role-checked route? | Moot: the owner is replacing Django with Rust (2026-12-27); the plan assumes Rust is the only decider, so building starts now. |
| D2 | Per-action grants for every area, or for admin areas only? | Admin areas only; workspaces (mentor, enabler, intern) stay one permission each. |
| D3 | Who edits roles at launch? | Admins only; delegation per area later. |
| D4 | Does granting a sensitive permission need a second Admin? | No: audit, an alert to the Admins, and undo, as the owner ruled for nominations. |
| D5 | May Admins create new scoped roles (a "Zonal Events Lead")? | Yes, with the scope kinds of 4.4 only. |
| D6 | Keep per-person direct grants? | Yes, with a required reason and an optional expiry. |
| D7 | Expiry on role links (intern tenures, event teams)? | Yes, optional. |
| D8 | Execom titles (`is_execom_role`): labels or access? | Labels; they grant nothing today. |
| D9 | The 13 management types no check reads (Campus, Hackathon, User Management, Task Management, Interest Group, College Levels, Karma Voucher, Error Log, Dynamic Type, Manage Roles, Manage Locations, Channels, Url Shortener). | Map the 9 whose area exists to their actions (legacy set only); drop Hackathon (retired, ADR 0035); keep the meta ones (Dynamic Type, Manage Roles, User Management) Admin-only. |
| D10 | Campus, zonal and district scopes: derived from the holder's own college, or explicit on the link? | Derived, as today; explicit links only for new roles that ask for them. |
| D11 | Discord role sync from these roles? | Out of scope for this plan. |
| D12 | Extend `dynamic_role` and `dynamic_user`, or new grant tables? | New tables `role_grant` and `user_grant`; the old rows are migrated and the old tables dropped after the switch. |

## 11. What does not change

- Handlers ask for permissions by name, as they do now.
- Unverified links grant nothing; verification keeps its flow.
- The token's roles never decide access.
- The boards and ranks count the same people.
