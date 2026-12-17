# Campus Lead

- Enum: `CAMPUS_LEAD` (`utils/types.py`)
- Group: Campus
- Holders on the dev clone: 2 verified

## Definition

Leads the community chapter at a college and organises its events and learning circles.

## How it is obtained

- Assigned or verified by Admins.
- Handed on by the current Campus Lead or a Lead Enabler of the same college (`dashboard/campus/transfer-lead-role/`).

## How it is lost

- Removed by Admins.
- Replaced when the role is transferred to someone else at the college.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Same campus write powers as Lead Enabler; each can transfer the other's role.
- Appoints Enabler, Lead Enabler, `{code} CampusIGLead`, `{code} CampusIGCoLead` and catalogue execom titles at their college.
- Nominates Campus Mentors (an Admin approves).
- Verifies college membership links for their own college.
- The college is the caller's own college link (`dashboard/campus/dash_campus_helper.py:9-21`).

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/campus | 43 (every campus write and read) |
| dashboard/events | 7 (campus approval and publishing) |
| dashboard/user | 4 (org-link verification for their college) |
| dashboard/company | 2 |
| dashboard/mentor | 1 (campus mentor nomination) |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
