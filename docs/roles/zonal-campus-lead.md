# Zonal Campus Lead

- Enum: `ZONAL_CAMPUS_LEAD` (`utils/types.py`)
- Group: Regional campus leadership
- Holders on the dev clone: 1 verified

## Definition

Coordinates campus leads and campus activities across a zone.

## How it is obtained

- Assigned or verified by Admins.

## How it is lost

- Removed by Admins.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- The zone is not stored on the role. It is the zone of the caller's own newest college link (`dashboard/zonal/dash_zonal_helper.py:5`).
- Not chained to District Campus Lead or Campus Lead: the role reaches no district or campus endpoint.
- Shares campus-event publishing with Campus Lead and District Campus Lead.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/zonal | 7 (its zone) |
| dashboard/events | 4 (campus event publishing) |
| dashboard/media_content | 14 (writes) |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
