# Roles (`crates/roles`)

The roles module manages the role table: the admin list and its spreadsheet, creating, renaming and deleting roles, the lists of a role's holders, and taking a role away from many users at once. Wave 3 ports Django's `api/dashboard/roles/` (`dash_roles_views.py`). Granting roles stays on Django until the intern, mentor and company modules move (discovery D, Q7).

| Part | Routes | Access | Status |
|---|---|---|---|
| Admin list | `dashboard/roles/` (GET) | Admins (`role.manage`) | served |
| Spreadsheet | `dashboard/roles/csv/` (GET) | Admins (`role.manage`) | served |
| Create | `dashboard/roles/` (POST) | Admins (`role.manage`) | served |
| Edit, delete | `dashboard/roles/{roles_id}/` (PATCH, DELETE) | Admins (`role.manage`) | served |
| Holders | `dashboard/roles/user-role/{role_id}/` (GET) | Admins (`role.manage`) | served |
| Holders with pictures | `dashboard/roles/bulk-assign/{role_id}/` (GET) | Admins (`role.manage`) | served |
| Bulk removal | `dashboard/roles/bulk-assign/{role_id}/` (PATCH) | Admins (`role.manage`) | served |

## Stays on Django

`POST` and `DELETE dashboard/roles/user-role/` (one grant or removal), `POST` and `PUT dashboard/roles/bulk-assign/{role_id}/` (bulk grants), `POST dashboard/roles/bulk-assign-excel/` and `GET dashboard/roles/base-template/`. Rust names these paths only so that `{roles_id}` never takes them, and answers them as routes it does not serve (404), so the proxy keeps sending them to Django.

## Behaviour

- **The list** is paged (`pageIndex`, `perPage`), searched (`search` on the id, title, description and the two editors' names) and sorted (`sortBy` on title, description, members, updated_by, created_by, updated_at, created_at, ties by id); without `sortBy` it is in id order. Each row is Django's: `id`, `updated_by` and `created_by` (full names), `members`, `title`, `description`, `updated_at`, `created_at`, `is_execom_role`. `members` counts verified links. All counts of a page are read in one query.
- **The spreadsheet** (`Roles.csv`, gzip) has the same columns for every role, in id order, read page by page.
- **Holder lists** show the active accounts that hold a link to the role, verified or not, paged and searched on muid and full name (`sortBy` on muid and full_name, ties by id). `user-role/{role_id}/` rows are `id`, `full_name`, `muid`, `verified`; `bulk-assign/{role_id}/` rows are `id`, `muid`, `full_name`, `profile_pic`, `verified`. An unknown role gives an empty list, as Django's did.
- **A create or edit** reads `title` (trimmed, 1 to 75 characters, required to create), `description` (at most 300, may be null) and `is_execom_role`, and ignores every other key. Field errors are `general: [{field: [message]}]`, as Django's. A title another role holds, compared through the column's collation (case and accents folded), is refused: "A role with this title already exists."
- **System roles.** Every fixed role title (`Admins`, `Campus Lead`, `Mentor`, ...) and every interest-group role title (`"{code} IGLead"`, `"{code} CampusIGLead"`, `"{code} CampusIGCoLead"`, `"{code} CampusLead"`, `"{cluster} ClusterIGLead"`) is a system role. Its title is never changed ("The 'Admins' role is a system role and cannot be renamed."), though its description and `is_execom_role` may be; it is never deleted ("... cannot be deleted."). No role is created or renamed into such a title, compared folded ("'admins' is reserved for a system role. Choose another title.").
- **A delete** is refused while anything uses the role ("This role is in use (role links: 3, capability grants: 1) and cannot be deleted.", [ADR 0023](../../adr/0023-location-delete-refused-while-in-use.md)).
- **Unknown ids** in an edit, delete or bulk removal are a 400, "Role not found.".
- **Audit.** A create, an edit that changes something, a delete and every link a bulk removal takes write a `system_action_log` row in the same transaction, with the old and new values.
- **After the commit** Discord hears of a create (`role<|=|>create<|=|>{title}`), a rename (`role<|=|>edit<|=|>{new}<|=|>{old}`, only when the title changed) and a delete, with the saved titles. A rename clears the cached roles of its holders in one Redis round trip and moves Django's capability version on, as capability grants name roles by title.
- **Bulk removal** reads `users` as Django's `request_list` does (a JSON list or single value, or a repeated form field), drops empty values and repeats, and takes at most 1000 users ("At most 1000 users per request."). `Admins`, `Mentor` and `Company` are refused ("The 'Mentor' role cannot be removed in bulk. Remove this role per user through user-role/."). The listed users' rows are locked in id order, then their links to the role. A caller listed among them is refused (403, "You can't change your own roles. Ask another admin."). Every link of the role each active listed user holds goes, interest-group ones too; the links of suspended and erased accounts stay, as the holder lists leave those accounts out ([ADR 0012](../../adr/0012-account-deletion-is-soft-delete.md)). Taking Intern or Intern Lead away moves the intern's team membership as Django does. The answer counts users: "Successfully removed the '{title}' role from 2 users". After the commit the users' cached roles are cleared and Discord hears of the removal, 40 user ids a message (`bulk-role<|=|>delete<|=|>{title}<|=|>{ids}`).
- Any other method on these paths answers 405 in the envelope, the `bulk-assign/` collection included.

## Data

Reads `role`, `user_role_link`, `user`, `dynamic_role` (the in-use check) and the profile pictures; writes `role`, `user_role_link`, `system_action_log`, and on intern removals `user_intern_team_link` and `intern_history`.

## Differences from Django

| Number | Change |
|---|---|
| W3-ROL-1 | Method and path pairs Django routed to handlers that always failed (500) answer 405, `bulk-assign/` included. |
| W3-ROL-2 | An unknown role id is a 400, "Role not found.". Django failed with 500. |
| W3-ROL-4 | A role is deleted only while no link and no capability grant uses it, and a system role never (Q1). Django cascaded every link and grant away. |
| W3-ROL-5 | `title` is required, trimmed and 1 to 75 characters; a folded duplicate is a 400 on create and edit; `id`, `created_by`, `updated_by` and `members` in a body are ignored; Discord gets the saved title, and an edit message only when the title changed. |
| W3-ROL-6 | `sortBy=members` sorts by the verified member count, then id. Django sorted by link id through a join, so a role showed many times per page. |
| W3-ROL-13 | A bulk removal locks the users' rows in id order and counts users, not links. |
| W3-ROL-14 | The spreadsheet reads its counts and names in a fixed number of queries. |
| W3-ROL-15 | A rename clears its holders' cached roles in one round trip. |
| W3-ROL-19 | Holder rows carry `verified` (additive), as the list shows pending links too. |
| W3-ROL-20 to -23 | Sensitive: see the confidential list (owner rulings Q1, Q3 and Q4). |
| Q4 | `Admins`, `Mentor` and `Company` are not removed in bulk. |
| Choice | A bulk removal takes at most 1000 users; Django had no cap. |

## Tests

`crates/server/tests/api/roles/` (`reads.rs`, `writes.rs`, `bulk.rs`); hand mutants in `mutants/w3_roles.py`.
