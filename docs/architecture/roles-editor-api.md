# The role editor API (roles-as-data plan, steps 4, 8 and 9)

- Status: **built**, 2026-12-27, in the `roles` crate (`src/access/`), served by `mulearn-api`. `roles sync` and the break-glass command (below) are not built yet. The dashboard's Access screens ([mockup](../../../mockups/access-control-centre/index.html), outside this repository) read and write only these routes.
- Decisions it follows: D3 (Admins edit), D4 (no second approver: audit, alert, undo), D5 (new scoped roles of the 4.4 kinds), D6 (direct grants with a reason and an optional expiry), D7 (link expiry), D10 (derived campus, zone and district scopes), from [roles-as-data-plan.md](roles-as-data-plan.md).

## Who may call what

Two new permissions, area `access`, both granted to Admins only and both `sensitive` (plan, rule 15):

| Permission | Lets the holder |
|---|---|
| `access.view` | Read the editor: roles, grants, holders, people's access, permission holders, checks, the audit log |
| `access.edit` | Change roles, grants, assignments and direct grants, and undo audit entries |

`GET /api/v1/me/access` needs only a login. Every other route answers 403 (`statusCode: 403`, Django's role text) without its permission, before reading the body.

## Rules every write keeps

1. **One transaction.** Each write locks what it changes (the role row, or the user row first for assignments and direct grants), checks, writes, and records one `access_audit` row with the before and after state, then commits. Caches are invalidated after the commit only: `grants_changed()` for role grants, `invalidate(user)` for links and direct grants.
2. **The Admins role is read-only.** Its grants, its title and its holders cannot be changed here (a lockout would need the break-glass command). Its holders change only through role verification.
3. **System roles are locked** (`is_locked`): no rename, no delete, no kind or scope change. Their grants can change, except the Admins role's.
4. **Labels grant nothing.** A role of kind `label` takes no grants; a role of kind `access` may. Nor do the roles that only mark accounts, whatever their kind: Student and the interest groups' member labels (accounts get them without an admin choosing them), Mulearner, Pre Member and Suspended ("Student only marks accounts: it takes no grants."). A role with grants or a capability grant is never edited into a member label ("A role that grants permissions can't become an interest group's member role.", here and on the roles page). The groups module creates a group's member label as a `label` and its lead roles as locked `system` roles.
5. **A grant fits the role.** `scope_rule` must be one of `ScopeRule::allowed(permission, role.scope_kind)`. A sensitive permission goes only on a role of scope `none` ("access.edit is sensitive: only a role of scope none may grant it."), so no one holds it "in one group" while it is decided everywhere.
6. **No escalation.** A caller grants or assigns only what they hold themselves everywhere. With Admins the only editors this always holds; the check stays so that delegating `access.edit` later (D3) cannot widen anyone's reach. A system role's title carries powers its grants do not show (the code's title rules, handlers that read titles, the Discord bot), so giving or taking back a system role also needs `role.manage` (403, "Giving or taking back a system role needs role.manage: its title carries powers its grants do not show.").
7. **Never the last.** No write may leave no holder of `access.edit` (or of `role.manage`) for good among active accounts: only links and direct grants without an end date count, so a holder whose time runs out tomorrow does not keep the permission held ("No one else would hold role.manage without an end date. Give it to someone else first."). A write that may take a holder away first locks that permission's `role_grant` rows, then its `user_grant` rows (`rules::guard`), after the role row and before the link or direct grant it changes. Connections run at READ COMMITTED, which takes no gap locks, so both tables are locked: when no role grants the permission its direct grants are the rows two removals meet on. Two removals of the last two holders then queue there, and the second sees the first; the checks read holders with locking reads, so they see committed rows, not the transaction's snapshot. Outside the editor, the Admins role's own floor (`admin_floor`, the protected system admin) keeps these permissions held: the old roles page, bulk removals and account erasure do not run this check.
8. **Direct grants** need a reason (1 to 300 characters) and may carry an expiry in the future; `assigned` needs an interest group.
9. **Links** created here are verified and active, carry `assigned_by` and an optional future `expires_at`, and need an interest group exactly when the role's scope kind is `ig` or `ig_campus`.
10. **Undo** reverses one audit entry when the state it changed is still the state it left; otherwise it refuses ("This changed again since. Undo the later change first."). What an undo gives back is checked as a give is checked today: the account must still be active ("This person's account is no longer active."), a system role needs `role.manage`, and a direct grant put back must use a rule it may use, name a group that still exists, and not be held already. An undo is itself an audit entry (`undoes`) and cannot be undone in turn; undo the later change instead. A role delete cannot be undone, and neither can seed, sync or break-glass entries.
11. **Not one's own.** No one gives or takes back their own roles or direct grants here (403, as `user-role/` refuses it), and no one changes a role they hold through the grants page while it would take away their own `access.edit`. The person is compared by the id of the row the write locked, not the id in the request.

## Routes

Prefix `/api/v1/dashboard/access`. Responses use the usual envelope; lists are paginated as elsewhere (`pageIndex`, `perPage`, `search`).

### Read (`access.view`)

| Route | Answer |
|---|---|
| `GET /catalogue/` | Every permission (`name`, `area`, `label`, `sensitive`, `scopes`), the bundles, the scope rules, the role kinds |
| `GET /roles/` | Every role: `id`, `key`, `title`, `kind`, `scope_kind`, `locked`, `holders` (held links), `grants` (count) |
| `GET /roles/{id}/` | The role, its grants (`permission`, `scope_rule`, `created_by`, `created_at`) and `allowed`: for each permission the rules it may use on this role, as rule 5 decides it (none on a label or a role that only marks accounts, no sensitive permission on a scoped role) |
| `GET /roles/{id}/people/` | Held links: user (`id`, `muid`, `full_name`), interest group, `assigned_by`, `created_at`, `expires_at` |
| `GET /people/{user_id}/` | The person, their links (held, pending, expired, revoked), direct grants, and `effective`: every permission and where they hold it, decided by the grant tables |
| `GET /permissions/{name}/` | Roles that grant it (with rule and holder count) and direct grants of it |
| `GET /check/?user=&permission=&ig=` | `allowed` and `why`: the grants that give it (role and link, or direct grant), or that none does |
| `GET /audit/?role=&user=&action=` | Audit entries, newest first: actor, action, role, user, before, after, reason, undone or not |

### Write (`access.edit`)

| Route | Does | Audit `action` |
|---|---|---|
| `POST /roles/` `{title, description?, scope_kind}` | A new access role; key from the title | `role.create` |
| `PATCH /roles/{id}/` `{title?, description?}` | Renames or describes a role that is not locked | `role.update` |
| `DELETE /roles/{id}/` | Deletes a role that is not locked or reserved while no link still in force (held or awaiting verification, not taken back, not expired) and no capability grant uses it ("This role is in use (role links: 1) and cannot be deleted."); its grants, and its links taken back or expired, go with it, their history kept in the audit trail. The roles page (`DELETE /dashboard/roles/{id}/`) still counts every link | `role.delete` |
| `POST /roles/{id}/grants/preview/` `{grants: [{permission, scope_rule}]}` | Changes nothing: what the new grant set adds and removes, and how many people gain or lose each permission | none |
| `PUT /roles/{id}/grants/` `{grants: [...], reason?}` | Replaces the role's grants | `role.grants` |
| `POST /roles/{id}/people/` `{user_id, ig_id?, expires_at?}` | Assigns the role (through `roles::grant::hold`, so Discord sync and the role audit run as for `user-role/`) | `link.create` |
| `DELETE /roles/{id}/people/{link_id}/` | Revokes the link (`revoked_at`, `revoked_by`) | `link.revoke` |
| `POST /people/{user_id}/grants/` `{permission, scope_rule, ig_id?, reason, expires_at?}` | A direct grant | `grant.create` |
| `DELETE /people/{user_id}/grants/{id}/` | Removes a direct grant | `grant.delete` |
| `POST /audit/{id}/undo/` | Reverses the entry (rule 10) | the reverse action, with `undoes` |

### Me

`GET /api/v1/me/access` answers `{"permissions": [{"name": "voucher.view", "scope": "everywhere"}, {"name": "ig.edit", "scope": {"igs": ["…"]}}]}` for the caller, decided as checks are decided (the setting's source), from `Permissions::all_access`. Clients use it instead of role titles (plan, step 7).

## New permissions

A permission added to the code after the seed has no rows, so in grants mode nobody would hold it. `mulearn-api roles sync` adds the code's default grants for every permission the tables have never seen: one not named in the `seed` or an earlier `sync` audit row (each lists the permission names it covered). A permission an Admin removed from every role is named there, so a sync never brings it back. The deploy runs `roles sync` after the binary changes, as it runs alters.

## Break-glass

`mulearn-api access grant-admin <muid>` gives the Admins role to an existing, active account from a shell on the server, with an audit row (`action = 'break_glass'`, no actor). It is the way back if every Admin is lost.

## Tests

API tests in `crates/server/tests/api/access/` (`editor_read.rs`, `editor_write.rs`, `editor_guard.rs`, `editor_rules.rs`, `expiry_reads.rs`):
- access: anonymous (403, as the whole API answers it), without the permission, and a write refused before its body is read;
- the exact bodies of every route, the rows and audit rows written, and that a decision changes at once in grants mode;
- each refusal of the rules above;
- two burst tests for the last-holder rule: two link revokes, and a link revoke racing a direct take-back;
- undo of one entry while the state still holds, its refusal once it does not, and its re-checks (an inactive account, a grant held again, a rule no longer allowed);
- the lock order of a direct take-back (it waits at the guard before locking its grant), holding a permission in one group only, roles that only mark accounts, system roles, a look-alike id for oneself, a holder whose time runs out, and a delete once no link is in force;
- the reads outside the editor that skip links taken back or expired (the user directory's role filter, the leaderboard's peer groups, an event's campus reviewers, the public enablers list).

Unit and doc tests cover the pure rules (`fit`, `direct_rules`, `expiry`, `allowed`, the grant diff, the audit filter). Hand mutants of the rules are recorded in the commit.

## Response shapes

Field names are snake_case. Times are ISO 8601 UTC (`platform::time`). `null` where a value is absent. A person is `{"id", "muid", "full_name"}`, a group `{"id", "code", "name"}`, a role reference `{"id", "title", "key", "kind"}`. A scope is `"everywhere"` or `{"igs": [group, ...]}`.

**Role** (lists and details):

```json
{"id": "…", "key": "campus_lead", "title": "Campus Lead", "description": null, "kind": "system",
 "scope_kind": "campus", "locked": true, "read_only": false, "marks": false, "holders": 612, "grants": 8, "created_at": "…"}
```

`read_only` is true for the Admins role only (rule 2). `marks` is true for a role that only marks accounts (rule 4): it takes no grants, whatever its kind.

| Route | `response` |
|---|---|
| `GET /catalogue/` | `{"permissions": [{"name", "area", "label", "sensitive", "scopes"}], "bundles": [{"name", "label", "actions"}], "scope_rules": [...], "scope_kinds": [...], "role_kinds": [...]}` |
| `GET /roles/` | `{"roles": [Role, ...]}`, by title |
| `GET /roles/{id}/` | `{"role": Role, "grants": [{"permission", "scope_rule", "created_by": person, "created_at"}], "allowed": {"<permission>": ["everywhere", ...]}}` |
| `GET /roles/{id}/people/` | the paged shape (`{"data": [...], "pagination": {...}}`), each `{"link_id", "user": person, "ig": group, "assigned_by": person, "created_at", "expires_at"}` |
| `GET /people/{user_id}/` | `{"user": person, "links": [{"link_id", "role": role ref, "ig": group, "state": "held" or "pending", "inactive", "revoked", "expired", "assigned_by", "created_at", "expires_at", "revoked_at"}], "direct": [{"id", "permission", "scope_rule", "ig", "reason", "expires_at", "expired", "created_by", "created_at"}], "effective": [{"permission", "scope", "because": [{"role": role ref, "link_id", "scope_rule"} or {"direct": id, "scope_rule"}]}]}` |
| `GET /permissions/{name}/` | `{"permission": catalogue entry, "roles": [{"role": role ref, "scope_rule", "holders"}], "direct": [{"id", "user": person, "scope_rule", "ig", "reason", "expires_at"}]}` |
| `GET /check/` | `{"user": person, "permission", "ig": group, "allowed": bool, "scope": scope or null, "because": [...]}` |
| `GET /audit/` | the paged shape, each `{"id", "created_at", "actor": person, "action", "role": role ref, "user": person, "before", "after", "reason", "undoes", "undone_by", "undoable"}`; a role that no longer exists is referenced by the last state the trail keeps of it (its delete entry's `before`, else its latest create or change), or as `{"title": "Deleted role", "key": null, "kind": "deleted"}` when the trail keeps none (a role deleted by the roles page or a group's delete) |
| `POST /roles/`, `PATCH /roles/{id}/` | `{"role": Role}`; message "Role created." / "Role updated." |
| `DELETE /roles/{id}/` | `{}`; "Role deleted." |
| `POST /roles/{id}/grants/preview/` | `{"added": [{"permission", "scope_rule"}], "removed": [...], "changed": [{"permission", "from", "to"}], "holders": n}` |
| `PUT /roles/{id}/grants/` | `{"role": Role, "grants": [...]}`; "Grants saved." |
| `POST /roles/{id}/people/` | `{"link": {"link_id", "user", "ig", "assigned_by", "created_at", "expires_at"}}`; "Role given." |
| `DELETE /roles/{id}/people/{link_id}/` | `{}`; "Role taken back." |
| `POST /people/{user_id}/grants/` | `{"grant": direct grant}`; "Permission given." |
| `DELETE /people/{user_id}/grants/{id}/` | `{}`; "Permission taken back." |
| `POST /audit/{id}/undo/` | `{"entry": audit entry}`; "Undone." |
| `GET /api/v1/me/access` | `{"permissions": [{"name", "scope": "everywhere" or {"igs": [id, ...]}}]}` |

Refusals are 400 with the reason as the general message (`{"message": {"general": ["…"]}}`), 403 for a missing permission or a change to one's own access, 404 (`statusCode: 404`) for an unknown role, person, link, grant or audit entry.
