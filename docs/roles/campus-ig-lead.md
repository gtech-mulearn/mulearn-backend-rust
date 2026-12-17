# `{code} CampusIGLead`

- Enum: `IG_CAMPUS_LEAD_ROLE(code)` (`utils/types.py`)
- Group: Campus
- Holders on the dev clone: 1 verified (all IGs)

## Definition

"<IG> Interest Group Campus Lead": leads one interest group's chapter at one college. It is an execom role (`is_execom_role = 1`). One role row exists per IG (for example `WEBDEV CampusIGLead`).

## How it is obtained

- Created as a role row when the IG is created.
- Given to a chapter lead when a campus IG chapter is created or its lead changes (`dash_campus_helper.py:241-257`), or appointed by the Campus Lead or Lead Enabler.

## How it is lost

- Removed from everyone at the college when the chapter lead changes.
- The role row is deleted with its IG.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Belongs to one IG (`{code}`) and one college (the holder's college link).
- Old tokens may carry the pre-1.91 title `{code} CampusLead`; Django maps it to this title (`utils/permission.py:154-171`).

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/events | 4 (chapter events, collaboration, invites) |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
