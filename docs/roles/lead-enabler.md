# Lead Enabler

- Enum: `LEAD_ENABLER` (`utils/types.py`)
- Group: Campus
- Holders on the dev clone: 2 verified

## Definition

Senior enabler who coordinates and guides a group of enablers.

## How it is obtained

- Assigned or verified by Admins.
- Appointed at a college by its Campus Lead or Lead Enabler (`dashboard/campus/execom/`).
- Handed on through `dashboard/campus/transfer-enabler-role/`.

## How it is lost

- Removed by Admins, or by the college's Campus Lead or Lead Enabler.
- Replaced on transfer.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Same campus powers as Campus Lead; each can transfer the other's role.
- Works alongside Enabler on the enabler dashboard.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/campus | 43 |
| dashboard/enabler | 8 |
| dashboard/events | 3 (campus approval) |
| dashboard/mentor | 1 (campus mentor nomination) |

## In the Rust service

The profile answer has a `lead_enabler_verified` flag: true when the user holds a verified, active Lead Enabler link (`crates/profile/src/profile.rs:224`). No wave 0 route checks the role.

See [How access is decided](README.md#how-access-is-decided).
