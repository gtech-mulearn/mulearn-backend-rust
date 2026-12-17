# Fellow

- Enum: `FELLOW` (`utils/types.py`)
- Group: Platform staff
- Holders on the dev clone: 0 on the dev clone

## Definition

Senior community member recognised for long-term contribution and leadership.

## How it is obtained

- Assigned or verified by Admins.

## How it is lost

- Removed by Admins.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Works alongside Admins and Associate on tasks, vouchers and the URL shortener; alongside Admins on task reports; alongside Admins and Tech Team on error logs.
- No other role implies Fellow, and Fellow implies no other role.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/task | 15 operations (task CRUD) |
| dashboard/karma_voucher | 18 |
| url_shortener | 17 |
| dashboard/task_report | 5 |
| dashboard/error_log | 9 |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
