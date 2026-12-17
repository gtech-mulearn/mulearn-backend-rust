# Associate

- Enum: `ASSOCIATE` (`utils/types.py`)
- Group: Platform staff
- Holders on the dev clone: 2 verified

## Definition

Core community member who supports operations and initiatives across the organisation.

## How it is obtained

- Assigned or verified by Admins.

## How it is lost

- Removed by Admins.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Works alongside Admins and Fellow on tasks, vouchers and the URL shortener.
- Works alongside Admins on the career lab, and alongside Admins and IG Lead on media content and community partners.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/task | 15 |
| dashboard/karma_voucher | 18 |
| url_shortener | 17 |
| dashboard/career_lab | 7 |
| dashboard/media_content | 14 (writes) |
| dashboard/community_partner | 3 (writes) |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today. In wave 1, community-partner writes accept Associate.

See [How access is decided](README.md#how-access-is-decided).
