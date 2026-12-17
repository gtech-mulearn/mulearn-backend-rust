# Intern Lead

- Enum: `INTERN_LEAD` (`utils/types.py`)
- Group: Interns
- Holders on the dev clone: 5 verified

## Definition

Leads and coordinates a group of interns.

## How it is obtained

- Granted with `make_lead` at onboarding, or when an Admin promotes an intern (`is_lead=true`).

## How it is lost

- Removed when the lead flag is removed or the intern is deactivated.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Always held together with Intern.
- Scoped to the lead's own working team; Admins see all teams.
- Cannot review their own record.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/intern | 46 (manage-interns for their team) |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
