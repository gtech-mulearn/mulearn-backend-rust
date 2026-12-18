# IG Lead

- Enum: `IG_LEAD` (`utils/types.py`)
- Group: Interest groups
- Holders on the dev clone: 1 verified

## Definition

Leads an interest group and manages its activities, tasks and members. The role is platform-wide: it is not tied to one IG.

## How it is obtained

- Assigned or verified by Admins.

## How it is lost

- Removed by Admins.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Works alongside Admins on IG management (create, edit, delete, activate any IG).
- Different from `{code} IGLead`, which covers one IG.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/ig | 14 |
| dashboard/media_content | 14 (writes) |
| dashboard/community_partner | 3 (writes) |
| media | 1 (IG image upload grants) |

## In the Rust service

Community-partner writes (wave 1) check it: "IG Lead" writes any partner; a per-IG lead ("{code} IGLead") writes a partner only when every IG it is linked to, before and after the change, is one they lead, and it stays linked to at least one (W1-B29, [ADR 0032](../adr/0032-ig-leads-edit-their-own-igs-partners.md)). No other ported route checks it.

See [How access is decided](README.md#how-access-is-decided).
