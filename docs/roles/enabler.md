# Enabler

- Enum: `ENABLER` (`utils/types.py`)
- Group: Campus
- Holders on the dev clone: 2 verified

## Definition

Volunteer who enables learning by supporting learners, events and communities.

## How it is obtained

- Requested at signup (unverified until an Admin verifies it).
- Assigned or verified by Admins.
- Appointed at a college by its Campus Lead or Lead Enabler.

## How it is lost

- Removed by Admins, or by the college's Campus Lead or Lead Enabler.

Removal deletes the `user_role_link` row. A change clears the holder's 60 s role cache.

## Links to other roles

- Read-only campus staff, like an active campus-mentor grant.
- Works alongside Lead Enabler on the enabler dashboard.

## Permissions by module (Django, dev)

Counts are operations that list this role. The role may be one of several roles accepted. Module rules are in [permission-matrix.md](permission-matrix.md).

| Module | Operations |
|---|---|
| dashboard/campus | 20 (reads) |
| dashboard/enabler | 8 |
| dashboard/events | 3 (campus approval) |

## In the Rust service

Profile rank: a user who is not on the student board and holds no Mentor link at all (verified or not) but an Enabler link is ranked among verified Enabler holders if that link is verified, and gets no rank if it is not ([snapshot-and-rank.md](../modules/leaderboard/snapshot-and-rank.md)). No wave 0 route checks the role.

See [How access is decided](README.md#how-access-is-decided).
