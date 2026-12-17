# Learner roles and label roles

These roles exist in the `role` table, but no HTTP access check accepts them. Some change what data a user appears in.

## Learner roles

| Role | Enum | Definition | Holders (dev clone) | How it is obtained | What it does |
|---|---|---|---|---|---|
| Mulearner | `MULEARNER` | Default role for a registered member | 250 verified | Signup with no role chosen (verified) | Nothing |
| Student | `STUDENT` | Learner who is a student at a college or school | 35 verified | Signup (verified); linking a college or setting `is_student` in `dashboard/user/organization/` | **Student boards:** only users with a Student link and a College membership, in the Discord guild and not suspended, appear on the student leaderboards ([boards.md](../modules/leaderboard/boards.md)). It also filters the college serializer and the calendar. |
| Pre Member | `PRE_MEMBER` | Registered but not yet onboarded | 0 | Never assigned by code | Nothing |
| Suspended | `SUSPEND` | Account suspended | 0 | Never assigned by code | **Nothing.** Suspension is `user.suspended_at` and `suspended_by`, not this role. |

## Interest-group labels

| Role | Definition | How it is obtained | What it does |
|---|---|---|---|
| `{IG name}` (for example "Web Development") | "<IG> Interest Group Member". One row per IG, made when the IG is created. | Granted (verified) when a user adds the IG in `dashboard/profile/ig-edit/`. Removed when they drop it. | A membership label. It grants nothing. |
| `{code} CampusIGCoLead` | "<IG> Interest Group Campus Co-Lead", an execom role | Appointed by a college's Campus Lead or Lead Enabler | A label. It grants nothing, and it is left behind when its IG is deleted. |

**In the Rust service.** `PATCH dashboard/profile/ig-edit/` keeps the `{IG name}` labels in step with the user's interest groups, in one transaction ([interests.md](../modules/profile/interests.md)). It only touches roles that are interest-group member labels, so a role with any other purpose is never granted or removed through this route.

## Label roles

These titles are kept for display and for the Discord side. No HTTP route accepts them.

| Role | Enum | Definition | Holders (dev clone) | Notes |
|---|---|---|---|---|
| Discord Moderator | `DISCORD_MANAGER` | Moderates the Discord server | 2 | The Discord moderation API checks the **capability** "Discord Moderation", not this role. |
| Appraiser | `APPRAISER` | Reviews submissions and karma claims | 2 | Appraisal happens in the Discord bot. |
| Bot Dev | `BOT_DEV` | Maintains the bots | 1 | |
| Ex Official | `EX_OFFICIAL` | Former official or execom member | 0 | |
| Campus Activation Team | `CAMPUS_ACTIVATION_TEAM` | Activates college chapters | 0 | |

All five are on the campus execom blacklist: a Campus Lead cannot hand them out.

## Displayed roles

Profiles show every role link, verified or not. The profile answer has `roles` (titles, de-duplicated) and `role_verification` (title and `is_verified` per link). So a label or an unverified request can appear on a profile even though it grants nothing. See [profile.md](../modules/profile/profile.md).
