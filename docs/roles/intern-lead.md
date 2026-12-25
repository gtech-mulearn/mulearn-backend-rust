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
| dashboard/intern | 47 (guild minutes writes and manage-interns, for their team) |

## In the Rust service

Wave 4: `crates/interns` checks a verified link for guild minutes. Reads use `intern.minutes_read`, and writes use `intern.manage` for the Lead's own team only. `is_lead` in the team member list also reads a verified link ([interns/](../modules/interns/README.md)). Part 2 serves `manage-interns/` too: an Intern Lead manages the interns, tasks, leave and reviews of their own working team only, and the Admin-only routes (team create, deactivate and activate, and reassignment) refuse them with 403; a Lead edits only their own team's description.

See [How access is decided](README.md#how-access-is-decided).
