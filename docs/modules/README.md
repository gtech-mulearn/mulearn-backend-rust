# Modules

Each crate is a module. Each page in a module's folder documents one service inside it.

| Module | Routes | Who can call | Docs |
|---|---|---|---|
| `platform` | `/healthz`, `/readyz`, `/metrics` only | operations | [platform/](platform/README.md) |
| `identity` | `auth/user-authentication/`, `google-mobile/`, `apple-mobile/`, `refresh-token/`; `dashboard/user/forgot-password/`, `reset-password/verify-token/{token}/`, `reset-password/{token}/` (wave 2) | anyone (public) | [identity/](identity/README.md) |
| `leaderboard` | `leaderboard/*`, 9 operations | anyone (public) | [leaderboard/](leaderboard/README.md) |
| `profile` | `dashboard/profile/*`, 21 operations; `dashboard/home/learner/{summary,streak}/` (wave 3) | own data: logged-in owner; public profiles: anyone | [profile/](profile/README.md) |
| `catalog` | `dashboard/location/*/list/`, `public/list/{country,state,district,college}/`, `dashboard/college/`, `{id}/`, `change-college/`, `dashboard/location/{level}/` and `{id}/`, `dashboard/community-partner/` and `{id}/` (wave 1) | lists and partner reads: anyone (public); `change-college`: logged-in owner; location admin: Admins; partner writes: `community_partner.write` | [catalog/](catalog/README.md) |
| `catalog` (wave 4) | `dashboard/skill/`, `create/`, `dropdown/`, `{id}/`, `{id}/tasks/`; `dashboard/category/` and `{id}/`; `dashboard/channels/` and `{id}/`; `dashboard/feature/grit-meter/`, `app-version/` | reads: login; skill, category and channel writes: `catalog.manage`; feature saves: `settings.manage` | [catalog/](catalog/README.md) |
| `site` | `app/version/`, `top100/leaderboard/`, `public/global-count/`, `list-ig/`, `ig/list/`, `ig/{pk}/`, `jobs/`, `career-lab/{ongoing,previous}/`, `leaderboard/top-100/`, `list-ig-top100/`, `external/user/`, `campus-details/{code}/`, `gta-sandshore/`, `dashboard/coupon/verify-coupon/`, `list/levels/`, `profile-pic/{muid}/` (wave 1), `enablers/` (wave 3) | anyone (public) | [site/](site/README.md) |
| `events` | `public/events/`, `featured/`, `{id}/` (wave 1) | anyone (public); a login widens what is shown | [events/](events/README.md) |
| `calendar` | `calendar/ig-mentor/{id}/sessions/`, `campus-mentor/{id}/sessions/`, `company/{id}/sessions/`, `events/`, `ig/{id}/events/`, `campus/{id}/events/`, `company/{id}/events/`, `dashboard/calendar/events/` (wave 1) | anyone (public); a login shows meeting links and widens what is shown | [calendar/](calendar/README.md) |
| `notify` | `notification/`, `unread-count/`, `read-all/`, `read/`, `delete/all/`, `{id}/read/`, `{id}/archive/`, `{id}/` (wave 2, feed part) | login; own rows and the broadcasts that reach the caller | [notify/](notify/README.md) |
| `tasks` | `dashboard/task/list-task-type/`, `task-type/{id}/`, `channel/`, `ig/`, `organization/`, `level/`, `task-types/`, `events/`, `task/`, `active/`, `inactive/`, `{id}/` (wave 2, in progress) | reference lists: login; task types and `events/`: Admins; staff tasks: Admins, Fellow, Associate | [tasks/](tasks/README.md) |
| `groups` | `dashboard/ig/`, `get/{pk}/`, `list/`, `{pk}/join/`, `{pk}/leave/`, `request/`, `request/{pk}/`, `{pk}/activate/`, `{pk}/deactivate/`, `{pk}/`, `impact-projects/public/`, `{pk}/impact-projects/…` (wave 2) | lists: login or anyone; requests: Admins and Company; status and create: Admins, IG Lead; edits: a group's managers; delete: Admins | [groups/](groups/README.md) |
| `achievements` | `dashboard/achievement/list/`, `eligible/`, `progress/`, `claim/{id}/`, `issue-vc/`, `list/user/{muid}/`, `create/`, `update/{id}/`, `delete/{id}/`, `simulate/…`, `debug/…`, `rules/…`, `manual-issue/`, `revoke/`, `audit/{muid}/`, `issued-log/`, `bulk-issue/…` (wave 2) | learner routes: login; public list: anyone; the rest: Admins and the Achievement Management capability | [achievements/](achievements/README.md) |
| `users` | `dashboard/user/`, `csv/`, `{user_id}/`, `info/`, `preferences/`, `organization/`, `organization/list/`, `profile/update/`, `search/`, `verification/`, `verification/csv/`, `verification/{link_id}/`, `unverified-org-links/`, `unverified-org-links/{link_id}/` (wave 2, 21 operations; the password-reset trio is in `identity`) | own data: login; directory: anyone; admin tools and verification: Admins, Campus Leads for their college's organisation links | [users/](users/README.md) |
| `accounts` | `register/` (signup), `register/role/list/`, `colleges/`, `department/list/`, `company/list/`, `country/list/`, `community/list/`, `area-of-interest/list/`, `state/list/`, `district/list/`, `schools/list/`, `college/list/`, `location/`, `select-domains/`, `select-endgoals/`, `organization/create/`, `connect-discord/start/`, `connect-discord/`; `dashboard/profile/` (DELETE), `dashboard/profile/delete-code/` (wave 2, in progress) | anyone (lists); login (onboarding, erasure) | [accounts/](accounts/README.md) |
| `accounts` (wave 4) | `dashboard/referral/`, `send-referral/` | login | [accounts/](accounts/README.md) |
| `email_verification` | `register/email-code/`, `register/email-code/verify/`, `email-verification/status/`, `verify/request/`, `verify/confirm/`, `change/request/`, `change/confirm/` (wave 2, in progress) | anyone (signup codes); login (account) | [email_verification/](email_verification/README.md) |
| `campus` | `dashboard/zonal/` and `dashboard/district/`: `zonal-details/` or `district-details/`, `top-districts/` or `top-campus/`, `student-level/`, `student-details/`, `student-details/csv/`, `college-details/`, `college-details/csv/` (wave 3, 14 operations); `dashboard/enabler/`: `home-summary/`, `campuses/`, `campuses/{id}/review/`, `campuses/{id}/notes/` (GET, POST, PATCH, DELETE), `reports/` (wave 3, 8 operations); `dashboard/campus/`: `home-summary/`, `member-funnel/`, `circle-health/`, `recent-activity/`, `campus-list/`, `campus-details/`, `student-level/`, `weekly-karma/` (each also with `{org_id}/`), `{org_id}/`, `{org_id}/karma-by-cluster/`, `{org_id}/leaderboard/`, `student-details/`, `student-details/csv/`, `students/{muid}/activity/` (wave 3, 16 operations) | Zonal or District Campus Leads, for the region of their verified college; Enablers and Lead Enablers, for their verified colleges and their own notes; campus staff and members for their college; any login for any college's public pages | [campus/](campus/README.md) |
| `roles` | `dashboard/roles/`, `csv/`, `{roles_id}/`, `user-role/{role_id}/`, `bulk-assign/{role_id}/` (wave 3, 8 operations; granting stays on Django) | Admins | [roles/](roles/README.md) |
| `orgs` | `dashboard/organisation/institutes/{org_type}/`, `{org_type}/{district_id}/`, `{org_type}/csv/`, `info/{org_code}/`, `prefill/{org_code}/`, `create/`, `edit/{org_code}/`, `delete/{org_code}/`; `dashboard/organisation/departments/`, `create/`, `edit/{id}/`, `delete/{id}/`; `dashboard/organisation/verify/list/`, `verify/{uorg_id}/`; `dashboard/affiliation/`, `{affiliation_id}/`; `dashboard/organisation/institutes/org/affiliation/show/`, `create/`, `edit/{id}/`, `delete/{id}/`; `dashboard/organisation/affiliation/list/` (wave 3, 27 operations); `dashboard/organisation/merge_organizations/{organisation_id}/`, `transfer/`, `import/`, `base-template/`, the institute and department method aliases, `protected/organisation/institutes/{organisation_type}/{district_name}/`, `get-institutes/{district_name}/` (wave 4, 13 operations; nothing stays on Django) | anyone (the public organisation lists, per-client limit); the `protectionKey` header (partner list); Admins; holders of the Manage Organization capability (`transfer/`) | [orgs/](orgs/README.md) |
| `circles` | `dashboard/learningcircle/`: `list/`, `create/`, `info/{id}/`, `edit/{id}/`, `delete/{id}/`, `members/{id}/`, `user-circles/`, `join/{id}/`, `invite/{id}/`, `members/add/{id}/`, `invite/sent/{id}/`, `invite/status/` and `{link_id}/`, `transfer-lead/{id}/`, `leave/{id}/`, `members/remove/{id}/`, `meeting/create/`, `edit/`, `delete/`, `info/`, `list/`, `list-public/`, `rsvp/`, `join/`, `leave/`, `attendee-report/`, `report/`, `report/export/` (wave 4, 50 operations; 11 always-failing pairs answer 405) | roster and circle meeting lists: anyone; the rest: login, with lead, creator, member and attendee rules per route | [circles/](circles/README.md) |
| `projects` | `dashboard/projects/`, `{id}/`, `{id}/status/`, `{id}/members/`, `{id}/members/{member_id}/`, `vote/`, `vote/{id}/`, `comment/`, `comment/{id}/`; `dashboard/problem-statements/company/…`, `admin/…`, the list itself, `{id}/`, `{id}/interaction/`, `{id}/interaction/counts/`, `{id}/submission/` (wave 4, 39 operations) | projects: login, owner edits, owner or Admins delete; company statements: `company.workspace` and the caller's verified company; admin statements: `problem_statement.admin`; feed and detail: anyone (public) | [projects/](projects/README.md) |
| `companies` | `dashboard/company/`: `register/`, `status/`, `profile/`, `profile/public/{slug}/` and `jobs/`, `summary/`, `list/`, `{company_id}/`, `verify/{company_id}/`, `deactivate/`, `{company_id}/deactivate/`, `{company_id}/reactivate/`, `admin-link/…`, `jobs/`, `jobs/pending/`, `jobs/{job_id}/` and its `approve/`, `reject/`, `request-changes/`, `view/`, `analytics/`, `apply/`, `applications/`; `applications/me/`, `{app_id}/status/`, `withdraw/`, `resubmit/` (wave 4, part 1, 39 operations; `jobs/all/` is in `site`) | public pages and the view counter: anyone (cached, limited); registration and applications: login; staff routes: the owner, co-admins and active company mentors (owner ruling Q1); review and lifecycle: `company.admin` | [companies/](companies/README.md) |
| `server` | wires the above | n/a | [server/](server/README.md) |

## How to read a service page

Each service page has the same sections:
- **Routes**: method, path, who may call it.
- **Behaviour**: what it reads and writes, step by step.
- **Roles**: how the caller's roles, or the subject's roles, change the result. The full role catalogue is in [roles/](../roles/README.md).
- **Data**: tables read and written.
- **Caching and freshness**.
- **Changes from Django**: fixed latent bugs, by number.
- **Tests**: where the behaviour is pinned.

## Access words used everywhere

| Word | Meaning in code | Meaning for the caller |
|---|---|---|
| **public** | The handler takes no `AuthUser` | Anyone, with or without a token. A bad or expired token is ignored. |
| **login** | The handler takes `AuthUser` | A valid access token for an account that exists and is not suspended. Otherwise 403 + `statusCode: 1000`. |
| **owner** | login, and the handler only reads or writes the caller's own rows (`user.id()`) | The data is always the caller's. No route takes another user's id for writing. |
| **public profile** | public, and the subject's `user_settings.is_public` must be true | Anyone can read the data of a user who made their profile public. Otherwise 400 `Private Profile`. Suspended or unknown users give 400 `Invalid muid`. |
| **role rule** | an explicit check on verified role links or scope grants | Described per route. Wave 0 has no role-gated route. Roles only change the content of some answers. |

## Checklist for a new module

1. One crate: `lib.rs` (router, state), SQL in `repo.rs` or per-feature modules, pure domain functions, thin handlers.
2. Every handler is either public or takes `AuthUser`. Role rules are explicit code that reads verified links.
3. Every write that changes several of a user's rows locks the user's row first ([ADR 0017](../adr/0017-lock-user-row-in-profile-writes.md)).
4. Every list has a deterministic `ORDER BY`, with a unique last key.
5. Every error is an `ApiError` with Django's text. Every success is the envelope.
6. Files ≤ 400 lines. `//!` docs on every module, `///` on every public item, with runnable examples where useful.
7. Integration tests on `mu_test`, parity generators and rules in `tools/parity.py`, scenarios in `tools/bench_ops.py`.
8. A page here per service, and the module's rows in [roles/permission-matrix.md](../roles/permission-matrix.md).
