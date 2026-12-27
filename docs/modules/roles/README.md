# Roles (`crates/roles`)

The roles module manages the role table: the admin list and its spreadsheet, creating, renaming and deleting roles, the lists of a role's holders, and taking a role away from many users at once. Wave 3 ported Django's `api/dashboard/roles/` (`dash_roles_views.py`) except the grants; wave 4 ports the grants, single removals, the sheet import and its template, through one dispatcher that routes by role title to the intern, mentor and company modules. Nothing here stays on Django.

| Part | Routes | Access | Status |
|---|---|---|---|
| Admin list | `dashboard/roles/` (GET) | Admins (`role.manage`) | served |
| Spreadsheet | `dashboard/roles/csv/` (GET) | Admins (`role.manage`) | served |
| Create | `dashboard/roles/` (POST) | Admins (`role.manage`) | served |
| Edit, delete | `dashboard/roles/{roles_id}/` (PATCH, DELETE) | Admins (`role.manage`) | served |
| Holders | `dashboard/roles/user-role/{role_id}/` (GET) | Admins (`role.manage`) | served |
| Holders with pictures | `dashboard/roles/bulk-assign/{role_id}/` (GET) | Admins (`role.manage`) | served |
| Bulk removal | `dashboard/roles/bulk-assign/{role_id}/` (PATCH) | Admins (`role.manage`) | served |
| Users without the role | `dashboard/roles/bulk-assign/{role_id}/` (PUT) | Admins (`role.manage`) | served |
| Bulk grant | `dashboard/roles/bulk-assign/{role_id}/` (POST) | Admins (`role.manage`) | served |
| One grant, one removal | `dashboard/roles/user-role/` (POST, DELETE) | Admins (`role.manage`) | served |
| Sheet import | `dashboard/roles/bulk-assign-excel/` (POST) | Admins (`role.manage`) | served |
| Sheet template | `dashboard/roles/base-template/` (GET) | Admins (`role.manage`) | served |
| Access editor, reads | `dashboard/access/…` (GET), see below | Admins (`access.view`) | new (no Django twin) |
| Access editor, writes | `dashboard/access/…` (POST, PUT, PATCH, DELETE) | Admins (`access.edit`) | new (no Django twin) |
| The caller's permissions | `me/access` (GET) | any login | new (no Django twin) |

## Grants

One dispatcher (`grant`) takes every grant and single removal and routes by title, so no route writes an Intern, Intern Lead, Mentor or Company link by itself:

| Title | Grant | Removal |
|---|---|---|
| `Intern`, `Intern Lead` | `interns::membership` (team, tenure, history) | `interns::membership::on_roles_lost` |
| `Mentor` | `mentors::grant` (application, profile, scope grants, link) | `mentors::revoke` for each approved application |
| `Company` | `companies::lifecycle::roles` (company, organisation, link) | `companies::lifecycle::roles` |
| any other | a verified, active global link | the links are deleted |

## The access editor

The editor (`src/access/`) reads and changes roles as data: each role's per-action grants (`role_grant`), who holds a role (`user_role_link`, with `assigned_by` and an optional `expires_at`), and grants to one person with a reason (`user_grant`). Every change writes an `access_audit` row with the state before and after, and most can be undone. Its routes, rules and response shapes are in [roles-editor-api.md](../../architecture/roles-editor-api.md); the plan and its decisions are in [roles-as-data-plan.md](../../architecture/roles-as-data-plan.md). It reads the grant tables whatever `MULEARN_RS_ACCESS_SOURCE` says, so an Admin can prepare grants before an area switches to them. `me/access` answers from the source that decides checks.

- A role is given through the same dispatcher as `user-role/` (`grant::hold_in`), so Discord and the role audit run as for a grant there; Intern, Intern Lead, Mentor and Company are refused ("The Mentor role needs its own details: give it and take it back with /dashboard/roles/user-role/.").
- `access.edit` and `role.manage` always keep a holder for good (a link or direct grant without an end date). Removals lock the permission's `role_grant` and `user_grant` rows before the link or direct grant they change, so racing removals queue (see rule 7 of the API page).
- A system role is given and taken back only by holders of `role.manage`, the roles that only mark accounts (Student, member labels, Mulearner, Pre Member, Suspended) take no grants, and a sensitive permission goes only on a role of scope `none`. Undo re-checks what a give checks.
- The editor deletes a role while no link of it is still in force; links taken back or expired go with it. The roles page's delete below still counts every link.
- A plain grant through `user-role/` and every role the editor gives stamp `assigned_by` on the link.

## Behaviour

- **The list** is paged (`pageIndex`, `perPage`), searched (`search` on the id, title, description and the two editors' names) and sorted (`sortBy` on title, description, members, updated_by, created_by, updated_at, created_at, ties by id); without `sortBy` it is in id order. Each row is Django's: `id`, `updated_by` and `created_by` (full names), `members`, `title`, `description`, `updated_at`, `created_at`, `is_execom_role`. `members` counts verified links. All counts of a page are read in one query.
- **The spreadsheet** (`Roles.csv`, gzip) has the same columns for every role, in id order, read page by page.
- **Holder lists** show the active accounts that hold a link to the role, verified or not, paged and searched on muid and full name (`sortBy` on muid and full_name, ties by id). `user-role/{role_id}/` rows are `id`, `full_name`, `muid`, `verified`; `bulk-assign/{role_id}/` rows are `id`, `muid`, `full_name`, `profile_pic`, `verified`. An unknown role gives an empty list, as Django's did.
- **A create or edit** reads `title` (trimmed, 1 to 75 characters, required to create), `description` (at most 300, may be null) and `is_execom_role`, and ignores every other key. Field errors are `general: [{field: [message]}]`, as Django's. A title another role holds, compared through the column's collation (case and accents folded), is refused: "A role with this title already exists." An edit that would make a role with grants (a `role_grant` row or a capability grant) an interest group's member role is refused: "A role that grants permissions can't become an interest group's member role." (W3-ROL-28).
- **System roles.** Every fixed role title (`Admins`, `Campus Lead`, `Mentor`, ...) and every interest-group role title (`"{code} IGLead"`, `"{code} CampusIGLead"`, `"{code} CampusIGCoLead"`, `"{code} CampusLead"`, `"{cluster} ClusterIGLead"`) is a system role. Its title is never changed ("The 'Admins' role is a system role and cannot be renamed."), though its description and `is_execom_role` may be; it is never deleted ("... cannot be deleted."). No role is created or renamed into such a title, compared folded ("'admins' is reserved for a system role. Choose another title.").
- **A delete** is refused while anything uses the role ("This role is in use (role links: 3, capability grants: 1) and cannot be deleted.", [ADR 0023](../../adr/0023-location-delete-refused-while-in-use.md)).
- **Unknown ids** in an edit, delete or bulk removal are a 400, "Role not found.".
- **Audit.** A create, an edit that changes something, a delete and every link a bulk removal takes write a `system_action_log` row in the same transaction, with the old and new values.
- **After the commit** Discord hears of a create (`role<|=|>create<|=|>{title}`), a rename (`role<|=|>edit<|=|>{new}<|=|>{old}`, only when the title changed) and a delete, with the saved titles. A rename clears the cached roles of its holders in one Redis round trip and moves Django's capability version on, as capability grants name roles by title.
- **Bulk removal** reads `users` as Django's `request_list` does (a JSON list or single value, or a repeated form field), drops empty values and repeats, and takes at most 1000 users ("At most 1000 users per request."). `Admins`, `Mentor` and `Company` are refused ("The 'Mentor' role cannot be removed in bulk. Remove this role per user through user-role/."). The listed users' rows are locked in id order, then their links to the role. A caller listed among them is refused (403, "You can't change your own roles. Ask another admin."). Every link of the role each active listed user holds goes, interest-group ones too; the links of suspended and erased accounts stay, as the holder lists leave those accounts out ([ADR 0012](../../adr/0012-account-deletion-is-soft-delete.md)). Taking Intern or Intern Lead away moves the intern's team membership as Django does. The answer counts users: "Successfully removed the '{title}' role from 2 users". After the commit the users' cached roles are cleared and Discord hears of the removal, 40 user ids a message (`bulk-role<|=|>delete<|=|>{title}<|=|>{ids}`).
- **One grant** (`POST user-role/`) reads `UserRoleCreateSerializer`'s fields: `user_id`, `role_id`, and per title `team_id`, `join_date`, `end_date` (Intern, Intern Lead: "team_id is required when assigning the Intern or Intern Lead role."), `mentor_tier`, `ig_ids`, `org_id` (Mentor) and `company_name`, `company_description` (Company). Unknown keys, then the fields, then the title's own checks are refused in Django's general message. An unknown role is "Role not found."; an unknown or suspended user is "No user with this id.". The user row is locked, then the role row. An existing global link is verified and reactivated. The answer is Django's: "Role Added Successfully" with `mentor_profile_created` and `company_created`.
- **A Mentor grant** approves the newest open application of the tier and organisation, else a new one; it keeps its groups and gains the requested ones, within the five-group cap.
- **One removal** (`DELETE user-role/`) takes every link of the pair ("User Role deleted successfully"; none is "Role link not found."). Removing Mentor revokes every approved application; removing Company goes through the company module; removing Intern or Intern Lead moves the team membership. Removing `Admins` is refused for the system admin and unless two other verified, active Admins remain; those removals queue.
- **A bulk grant** (`POST bulk-assign/{role_id}/`) refuses `Admins` ("... Grant it one user at a time with POST /dashboard/roles/user-role/.") and Mentor and Company ("... requires additional provisioning. Use POST /dashboard/roles/user-role/ instead."). Intern and Intern Lead need an active `team_id` and take at most 200 users; each joins the team in its own transaction, and the refused ones are listed (`user_id`, `muid`, `reason`) without failing the rest: "Gave 2 of 3 users the 'Intern' role in {team}". Any other role is all or nothing: `users` must be UUIDs, at most 1000; the users are locked in id order and each must be active and hold no link, else one 400 names them ("One or more user IDs are invalid. Not found: a. Already hold the role: b."). The links go in one insert: "Successfully gave 2 users 'Student' role".
- **Users without the role** (`PUT bulk-assign/{role_id}/`) lists `id`, `muid`, `full_name`, `profile_pic` of the active users who hold no link to it.
- **The sheet import** (`POST bulk-assign-excel/`, the file under `user_roles_list`) takes an `.xlsx` of at most 2 MiB and 500 rows. The header row names `muid` and `role`, and may name `team`, `join_date` and `end_date`. Every row is checked and each refused one is listed with its reason (a repeat is "Duplicate entry"; "Invalid user muid: …", "Invalid role: …", "No team with code '…'.", "User … already has role …"). Intern and Intern Lead rows join the named team; Mentor rows make the person a mentor of the general tier through the mentors module; `Admins` and Company rows are refused. Every other row is a plain link, written together under the users' locks. The answer keeps `Success` and `Failed` and adds `success_count`, `error_count` and `errors` (`{muid, role, error}`), which the dashboard reads.
- **The template** (`GET base-template/`) is a workbook with the header row on `Sheet1` and the role titles and active team codes on `Data Definitions`.
- **After the commit** of a grant or removal the people's cached roles are cleared. Discord hears `user-role<|=|>update<|=|>{user}` for a grant and `bulk-role<|=|>{update|delete}<|=|>{title}<|=|>{ids}` (40 ids a message) for bulk grants and every removal.
- **Audit.** Every link a grant writes or verifies and every link a removal takes writes a `system_action_log` row in the same transaction (`ROLE_LINK_VERIFY`, `ROLE_LINK_DELETE`; Mentor grants `MENTOR_VERIFY`).
- Any other method on these paths answers 405 in the envelope, the `bulk-assign/` collection, `GET bulk-assign-excel/` and `POST base-template/` included.

## Data

Reads `role`, `user_role_link`, `user`, `dynamic_role` (the in-use check), `intern_teams` and the profile pictures; the editor also reads and writes `role_grant`, `user_grant` and `access_audit` (alter 2.09). Writes `role`, `user_role_link`, `system_action_log`, and through the intern, mentor and company modules their own tables (`user_intern_team_link`, `intern_history`, the mentor applications and profiles, the companies).

## Differences from Django

| Number | Change |
|---|---|
| W3-ROL-1 | Method and path pairs Django routed to handlers that always failed (500) answer 405, `bulk-assign/` included. |
| W3-ROL-2 | An unknown role id is a 400, "Role not found.". Django failed with 500. A grant to an unknown or suspended user is a 400, and a removal takes every link of the pair (two links were a 500). |
| W3-ROL-7 | A grant over an existing global link verifies and reactivates it. |
| W3-ROL-8 | A plain bulk grant names every unknown id and every holder in one 400, and writes nothing. |
| W3-ROL-9 | Sheet rows grant Mentor through the mentors module (general tier) and refuse Company; Django wrote plain links. |
| W3-ROL-10 | The sheet answer adds `success_count`, `error_count` and `errors`, which the dashboard reads. |
| W3-ROL-11 | The sheet is read within 2 MiB and 500 rows, its people, roles and teams in one query each, its plain links in one insert. |
| W3-ROL-12 | Removing one role reaches Discord (`bulk-role delete`). |
| W3-ROL-4 | A role is deleted only while no link and no capability grant uses it, and a system role never (Q1). Django cascaded every link and grant away. |
| W3-ROL-5 | `title` is required, trimmed and 1 to 75 characters; a folded duplicate is a 400 on create and edit; `id`, `created_by`, `updated_by` and `members` in a body are ignored; Discord gets the saved title, and an edit message only when the title changed. |
| W3-ROL-6 | `sortBy=members` sorts by the verified member count, then id. Django sorted by link id through a join, so a role showed many times per page. |
| W3-ROL-13 | A bulk removal locks the users' rows in id order and counts users, not links. Every grant and removal locks the user rows, then the role row. |
| W3-ROL-14 | The spreadsheet reads its counts and names in a fixed number of queries. |
| W3-ROL-15 | A rename clears its holders' cached roles in one round trip. |
| W3-ROL-19 | Holder rows carry `verified` (additive), as the list shows pending links too. |
| W3-ROL-20 to -23 | Sensitive: see the confidential list (owner rulings Q1, Q3 and Q4). |
| W3-ROL-24 | A plain bulk grant takes at most 1000 users and an intern bulk grant 200; Django had no cap. |
| W3-ROL-25 | Removing Mentor revokes the approved applications through the mentors module (`GRANT_REVOKED`); Django marked them rejected. |
| W3-ROL-26 | A Mentor grant reuses the open application of the tier and organisation and keeps the five-group cap. |
| W3-ROL-27 | Sensitive: see the confidential list. |
| W3-ROL-28 | An edit that would make a role with grants an interest group's member role is refused (the roles that only mark accounts take no grants). |
| Q4 | `Admins`, `Mentor` and `Company` are not removed or granted in bulk, nor through the sheet (`Admins`, Company); `Admins` is granted one user at a time. |
| Choice | A bulk removal takes at most 1000 users; Django had no cap. |

## Tests

`crates/server/tests/api/roles/` (`reads.rs`, `writes.rs`, `bulk.rs`, `grants.rs`, `many.rs`, `excel.rs`); hand mutants in `mutants/w3_roles.py` and `mutants/w4_interns2.py`. The editor's tests are in `crates/server/tests/api/access/` (`editor_read.rs`, `editor_write.rs`, `editor_guard.rs`, `editor_rules.rs`, `expiry_reads.rs`), with the seed and the deciding source in `seed.rs` and `decide.rs`.
