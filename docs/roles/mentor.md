# Mentor

- Enum: `MENTOR` (`utils/types.py`)
- Group: Mentoring
- Holders on the dev clone: 2 verified, 8 unverified (requests from signup)

## Definition

Guides learners in an interest group and helps them with their learning and projects.

## How it is obtained

- Requested at signup, with an optional preferred tier (IG_MENTOR or COMPANY_MENTOR). The link stays unverified.
- Granted (verified) when a mentor application is approved. Who approves depends on the tier: IG_MENTOR by the `{code} IGLead` of every IG named, or Admins; COMPANY_MENTOR by the company's owner or co-admins; CAMPUS_MENTOR and MENTOR by Admins.
- Company owners and co-admins can nominate company mentors, which are approved at once.
- Admins can assign a tier directly (`POST dashboard/mentor/admin/assign/`) and revoke one (`DELETE dashboard/mentor/admin/assign/<muid>/`).

## How it is lost

- Removed by Admins.
- Removed when no approved application remains.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- The role works with three other records: `user_mentor` (active flag), `mentor_application` (tier and status) and `mentor_scope_grant` (which IG, campus or company the mentor covers).
- Most mentor endpoints need the role **and** an active `user_mentor` row.
- Campus and company reach comes from scope grants, which are checked without the role.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/mentor | 42 (mentor side) |
| dashboard/task | 7 (dropdowns) |
| dashboard/events | 4 (approval with a grant) |

## In the Rust service

Profile rank: for a user who is not on the student board, any Mentor link, verified or not, decides the rank group before an Enabler link does. With a verified link the user is ranked among verified Mentor holders; with an unverified one the profile shows no rank ([karma.md](../modules/profile/karma.md#rank)). Mentor boards (`leaderboard/{ig,campus,company}-mentor/<id>/`) list mentors with an active, approved scope grant for that entity, ranked by completed sessions ([mentor.md](../modules/leaderboard/mentor.md)). No wave 0 route checks the role.

Since wave 4b the role grants `mentor.workspace` and nothing else ([ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md), item 4). The mentor routes ([mentors](../modules/mentors/README.md)) ask for it, then for an active `user_mentor` row, then read what the mentor may act on from `mentors::scopes`: the active grants of approved applications. Every grant and every removal goes through `mentors::grant` and `mentors::revoke`, which keep the application, the grants, the role link, the IG links, the persona and the audit trail in step; a removal always ends in `GRANT_REVOKED`, which can neither be edited nor approved again.

See [How access is decided](README.md#how-access-is-decided).
