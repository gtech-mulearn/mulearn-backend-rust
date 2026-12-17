# Admins

- Enum: `ADMIN` (`utils/types.py`)
- Group: Platform staff
- Holders on the dev clone: 4 verified, 0 unverified

## Definition

Administrators of the platform (DB description: "Administrators").

## How it is obtained

- Assigned by another Admin through `dashboard/roles/user-role/`, bulk assignment, or `dashboard/user/<id>/`.
- Verified by another Admin through `dashboard/user/verification/<link_id>/`.

## How it is lost

- Removed by another Admin (`DELETE dashboard/roles/user-role/`, `DELETE dashboard/user/verification/<link_id>/`).
- Deleting the role row removes it from every holder.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Verifies and assigns every other role link, but never their own.
- Approves CAMPUS_MENTOR and general MENTOR applications, and IG or company mentor applications when no IG lead or company is set.
- Verifies companies, which grants Company to the company's owner.
- Passes every capability check (`allow_admin=True`).
- Is **not** accepted on the zonal, district, enabler and campus-write dashboards, comic editing, or Comic Admin moderation. Those modules do not list Admins.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| Most management modules | 537 operations list Admins: roles, user, organisation, location, hackathon, dynamic management, achievement, task, karma vouchers, URL shortener, career lab, IG, mentor (admin side), events overrides, notifications and push (through capabilities) |

## In the Rust service

No wave 0 route checks this role. It does not change any answer Rust gives today. Wave 1 adds `platform::roles` (`Verified<R>`), the first role-gated routes in Rust. The first Admins-only routes there are location create, edit and delete.

See [How access is decided](README.md#how-access-is-decided).
