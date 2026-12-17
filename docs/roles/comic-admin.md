# Comic Admin

- Enum: `COMIC_ADMIN` (`utils/types.py`)
- Group: Platform staff
- Holders on the dev clone: 0 on the dev clone

## Definition

Manages the comic content and features on the platform.

## How it is obtained

- Assigned or verified by Admins.

## How it is lost

- Removed by Admins.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- The only role accepted for muComics comment moderation; Admins are not accepted there.
- The check uses the literal title `"Comic Admin"` (`api/muComics/comment/admin_views.py:26,93`), not the enum.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| muComics | 2 (comment moderation) |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
