# `{code} IGLead`

- Enum: `IG_LEAD_ROLE(code)` (`utils/types.py`)
- Group: Interest groups
- Holders on the dev clone: 0 on the dev clone

## Definition

"<IG> Interest Group Lead": manages one interest group. One role row exists per IG (for example `WEBDEV IGLead`).

## How it is obtained

- Created as a role row when the IG is created.
- Appointed through the per-IG edit with `leads` (`PATCH dashboard/ig/get/<pk>/`); the list replaces the whole set of holders.

## How it is lost

- Removed when left out of the `leads` list.
- The role row is deleted with its IG.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Verifies IG_MENTOR applications for its IG (it must lead every IG the application names).
- May view any IG, and edit only its own.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/ig | 6 |
| dashboard/mentor | 1 (IG mentor verification) |
| dashboard/events | 4 |
| dashboard/company | 2 |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
