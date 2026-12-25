# Intern

- Enum: `INTERN` (`utils/types.py`)
- Group: Interns
- Holders on the dev clone: 9 verified

## Definition

Member working with a team on a time-bound internship.

## How it is obtained

- Granted when an Admin or Intern Lead onboards or imports the intern (`dashboard/manage-interns/*`).
- Granted again when an intern is re-activated.

## How it is lost

- Removed when the intern is deactivated.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Always granted together with Intern Lead for leads.
- Self-service writes also need a current, working team membership.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/intern | 42 (self-service) |

## In the Rust service

Monthly student board: intern karma (`intern_karma_activity_log`) counts toward a student's monthly total ([ADR 0011](../adr/0011-monthly-board-counts-approved-karma.md)).

Wave 4: `crates/interns` serves the `dashboard/intern/` self-service routes with `intern.self`, the intern leaderboard and team list with `intern.board`, and guild minutes reads with `intern.minutes_read`. Only a verified link counts, and the routes also need a working membership row ([interns/](../modules/interns/README.md)).

See [How access is decided](README.md#how-access-is-decided).
