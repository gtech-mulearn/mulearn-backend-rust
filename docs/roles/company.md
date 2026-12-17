# Company

- Enum: `COMPANY` (`utils/types.py`)
- Group: Companies
- Holders on the dev clone: 7 verified

## Definition

Organisation account that works with the community, for example for hiring or partnerships.

## How it is obtained

- Requested at signup (unverified).
- Granted (verified) to `company.company_user` when an Admin verifies the company (`dashboard/company/verify/<id>/`).

## How it is lost

- Removed by Admins.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Most of the company module checks **company membership** (owner, accepted co-admin, or company-mentor grant), not this role.
- Problem statements need the role and ownership of the company.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/problem_statement | 8 (company side) |
| dashboard/task | 7 (dropdowns) |
| dashboard/ig | 6 (IG requests) |
| dashboard/events | 4 |
| media | 1 |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today.

See [How access is decided](README.md#how-access-is-decided).
