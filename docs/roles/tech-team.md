# Tech Team

- Enum: `TECH_TEAM` (`utils/types.py`)
- Group: Platform staff
- Holders on the dev clone: 0 on the dev clone

## Definition

Member of the technical team that builds and maintains the platform.

## How it is obtained

- Assigned or verified by Admins.

## How it is lost

- Removed by Admins.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Works alongside Admins and Fellow on error logs only.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/error_log | 9 |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
