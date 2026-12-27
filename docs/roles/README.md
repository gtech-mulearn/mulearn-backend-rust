# Roles

This folder describes the μLearn role model as the backend implements it on `dev` (61d7c949). It covers every role, how a user gets or loses it, how roles relate to each other, and what each role reaches in each module.

- [permission-matrix.md](permission-matrix.md): access per module and per role, and every route Rust serves today.
- [catalogue.json](catalogue.json): every permission with its area, label, default grant, `sensitive` flag and the scope kinds its holders use (`scopes`), the bundles (editor presets that tick every action of a split area), and the resource rules; generated from the code, a test keeps it current.
- [census-2026-12-27.md](census-2026-12-27.md): every role and its links by state, title-scoped roles, capability grants, and who reads role titles (step 1 of the [roles-as-data plan](../architecture/roles-as-data-plan.md); dev clone, made by `tools/roles_census.py`).
- One page per role, linked from the catalogue below.

Counts of holders come from the local dev clone (305 users), so they show shape, not production numbers.

## The model in one paragraph

A role is a row in the `role` table, and `role.title` is unique. A user holds a role through a `user_role_link` row with a `verified` flag and an `is_active` flag. **Only links that are both verified and active count for access.** Users hold several roles at once: Student, Mentor, Campus Lead and Enabler can all belong to one person. Every decision therefore asks "does the caller hold any of these verified roles?", never "what is the caller's role?". The access token carries a `roles` claim, but it lists unverified links too and goes stale, so **no access decision reads it**: Django stopped on 2026-12-12, and Rust never did ([ADR 0005](../adr/0005-deny-by-default-auth-extractor.md)).

## How access is decided

Access to an operation is one of these kinds. The words are the same ones the module pages use ([modules/README.md](../modules/README.md)).

| Kind | Rule | Example |
|---|---|---|
| **public** | No token needed. Some public routes read a token if one is sent and change the answer. | leaderboard boards, public profile by muid |
| **login** | A valid access token for an account that exists and is not suspended. | `dashboard/profile/` GET |
| **owner** | login, and the record must be the caller's own. | profile PATCH, socials, change-password |
| **role** | login, and a verified, active link to one of the listed roles. | location CRUD: Admins |
| **org** | login, and a relationship: the caller's college link, company owner or co-admin, intern team. | campus pages; company management |
| **scope** | login, and an active mentor scope grant (IG, campus or company) on an approved mentor application. | mentor boards' membership; campus read access for campus mentors |
| **capability** | login, and the capability is granted to the user, or to a role they hold, through dynamic management. Admins pass every capability check. | Push Notifications, Achievement Management |
| **service** | A machine credential, not a user. | the media worker's internal calls |

**The token check comes first.** Any non-public request needs a `Bearer` access token with a valid HS256 signature, an unexpired `expiry` claim, `tokenType == "access"`, and an account that exists and is not suspended (checked against the database, cached 60 s). A refusal is **403 with `statusCode: 1000`**, which the dashboard and app read as "refresh the session". See [auth-and-tokens.md](../modules/platform/auth-and-tokens.md).

**Role checks read the database.** Django's `current_roles` (`utils/permission.py:529`) reads verified, active links and caches them for 60 s per user. A change to a link clears that user's cache. Rust will use the same rule in `platform::permission` (planned for wave 1). A handler names a permission, such as `location.create`, and one table maps each permission to the roles and capabilities that grant it today. A refusal keeps Django's 403 text "You do not have the required role to access this page." Once every module is migrated, roles and their permissions become editable in the dashboard; [ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md) sets the constraints. That work is under way ([roles-as-data plan](../architecture/roles-as-data-plan.md)): the grant tables of alter 2.09 can be seeded from today's access (`mulearn-api roles seed`, [roles-seed.md](../operations/roles-seed.md)) and, by setting, decide checks per area.

**Scope grants are not roles.** A mentor's reach (which IG, campus or company they mentor) lives in `mentor_scope_grant`, next to the Mentor role. Some checks read the grant, some read the role, and some need both. The [Mentor](mentor.md) page lists which.

**Capabilities are not roles either.** `dynamic_role` and `dynamic_user` grant a named capability (a `ManagementType`) to a role or a person. Only 5 of the 18 capability types are checked anywhere: Achievement Management, Push Notifications, LC Reports, Manage Organization and Discord Moderation.

**Suspension is not a role.** The "Suspended" role blocks nothing. An account is suspended by `user.suspended_at` and `suspended_by`. Suspended users fail the token check and are hidden from every list.

## Role catalogue

28 roles: 24 fixed titles from `RoleType` (`utils/types.py:29-65`) and 4 kinds of title made per interest group.

| Role (DB title) | Group | What it is for | Page |
|---|---|---|---|
| Admins | Platform staff | Runs the platform; verifies role links; passes every capability check | [admins.md](admins.md) |
| Fellow | Platform staff | Senior member; tasks, vouchers, URL shortener, task reports, error logs | [fellow.md](fellow.md) |
| Associate | Platform staff | Core member; tasks, vouchers, URL shortener, career lab, media content, community partners | [associate.md](associate.md) |
| Tech Team | Platform staff | Error-log tools | [tech-team.md](tech-team.md) |
| Comic Admin | Platform staff | muComics comment moderation | [comic-admin.md](comic-admin.md) |
| Zonal Campus Lead | Regional | The zone of their own college | [zonal-campus-lead.md](zonal-campus-lead.md) |
| District Campus Lead | Regional | The district of their own college | [district-campus-lead.md](district-campus-lead.md) |
| Campus Lead | Campus | Leads a college chapter; every campus write | [campus-lead.md](campus-lead.md) |
| Lead Enabler | Campus | Same campus powers as Campus Lead; enabler dashboard | [lead-enabler.md](lead-enabler.md) |
| Enabler | Campus | Read-only campus staff; enabler dashboard | [enabler.md](enabler.md) |
| `{code} CampusIGLead` | Campus | Leads one IG's chapter at one college | [campus-ig-lead.md](campus-ig-lead.md) |
| IG Lead | Interest groups | Manages every interest group | [ig-lead.md](ig-lead.md) |
| `{code} IGLead` | Interest groups | Manages one interest group; verifies its IG mentors | [ig-code-lead.md](ig-code-lead.md) |
| Mentor | Mentoring | Mentor dashboard, with an active mentor record and scope grants | [mentor.md](mentor.md) |
| Company | Companies | Held by a verified company's owner account | [company.md](company.md) |
| Intern | Interns | Intern self-service | [intern.md](intern.md) |
| Intern Lead | Interns | Manages their own intern team | [intern-lead.md](intern-lead.md) |
| Student, Mulearner, Pre Member, Suspended, `{IG name}`, `{code} CampusIGCoLead` | Learners and labels | Learner state and labels; they grant no access | [learners-and-labels.md](learners-and-labels.md) |
| Discord Moderator, Appraiser, Bot Dev, Ex Official, Campus Activation Team | Labels | Titles kept for display and Discord; they grant no HTTP access | [learners-and-labels.md](learners-and-labels.md) |

## How roles relate

```
Admins ─── verify and assign every role link; approve campus and general mentors;
  │        verify companies (which grants Company); promote Intern Leads
  ├── Fellow, Associate ........ alongside Admins on tasks, vouchers, URL shortener
  ├── Tech Team ................ alongside Admins and Fellow on error logs
  │
  ├── Zonal Campus Lead ┐ each reaches the zone or district of their own college;
  ├── District Campus Lead ┘ no chain between them, or down to campus pages
  │
  ├── Campus Lead ⇄ Lead Enabler   same campus write powers; each can hand the other's role on;
  │       │                         both appoint execom roles and nominate Campus Mentors
  │       ├── Enabler ............. read-only campus staff
  │       ├── campus mentor grant . read-only campus staff for that college
  │       └── {code} CampusIGLead . one IG's chapter at the college
  │
  ├── IG Lead ................. manages every IG
  │       └── {code} IGLead ... manages one IG; verifies its IG mentors
  │
  ├── Company ................. the verified company's owner
  │       ├── co-admins ....... company managers without the role
  │       └── company mentor grant ... company members without the role
  │
  ├── Mentor .................. with user_mentor + mentor_application + scope grants
  │
  └── Intern Lead ⊃ Intern ..... granted together; a lead manages their own team
```

There is no hierarchy in the code. Admins are accepted only where a check lists them, and several dashboards (zonal, district, campus writes, enabler, comic moderation) do not list them. Each module names its own set of staff roles.

## How roles are obtained

| Path | Roles | Verified? |
|---|---|---|
| Signup (`register/`) | Student or Mulearner; or Mentor, Enabler or Company as a request | Student and Mulearner yes; Mentor, Enabler and Company no, until approved |
| Admin verification (`dashboard/user/verification/`) and role assignment (`dashboard/roles/*`) | any | yes; never on the admin's own links |
| Mentor approval (`dashboard/mentor/verify/`) | Mentor, plus scope grants | yes; who may approve depends on the tier (see [mentor.md](mentor.md)) |
| Company verification (`dashboard/company/verify/`) | Company, for the company's owner | yes |
| Campus appointments (`dashboard/campus/execom/`, transfers) | Enabler, Lead Enabler, `{code} CampusIGLead`, execom titles; Campus Lead by transfer | yes |
| IG lead appointment (`dashboard/ig/get/<pk>/` with `leads`) | `{code} IGLead` | yes |
| Adding an IG in the profile (`dashboard/profile/ig-edit/`) | `{IG name}` member label | yes |
| Intern onboarding (`dashboard/manage-interns/*`) | Intern, Intern Lead | yes |

Removal deletes the link row. `is_active`, `revoked_at` and `revoked_by` exist on `user_role_link` but are never written.

## Known issues

A separate audit of the role model found 28 items. Items 1 to 19 are security findings that are still open in Django. They are not described here, and each Rust port fixes the items that touch its routes. Items 20 to 28 are inconsistencies, listed below:

- Refusals use 403, 400 or 401 depending on the mechanism.
- 174 operations always answer 500 once past their access check, because the handler signature does not match the URL. Each wave answers 405 or a proper error instead.
- Displayed role lists include unverified links, but access uses verified links only.
- 13 of the 18 capability types are never checked.
- Some roles are defined but grant nothing (see [learners-and-labels.md](learners-and-labels.md)).
- Similar actions use different role sets, and there is no regional hierarchy.
