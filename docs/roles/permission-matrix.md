# Permission matrix

Part 1 lists every route Rust serves today, with its access and the ways roles change the answer. Parts 2 to 4 describe the whole Django backend (`dev`, 61d7c949) per module, so later waves can see what they must enforce. Each wave adds its routes to part 1 when it ships.

Access words are defined in [README.md](README.md#how-access-is-decided).

## 1. Routes served by Rust (waves 0 to 3, and sub-wave 4d)

Sub-wave 4d ported the routes waves 0 to 3 had left on Django; they sit in their area's table, marked "wave 4d".

### Identity (4)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| POST | `auth/user-authentication/` | public; 60 a minute per client, shared with `integrations/kkem/login/` (wave 5b) | No |
| POST | `auth/google-mobile/` | public | No |
| POST | `auth/apple-mobile/` | public | No |
| POST | `auth/refresh-token/` | public | No |

### Leaderboard (7)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `leaderboard/students/` | public | Yes: only users with a Student link (and a College link, in the guild, not suspended) are listed |
| GET | `leaderboard/students-monthly/` | public | Same as above |
| GET | `leaderboard/college/` | public | No |
| GET | `leaderboard/college-monthly/` | public | Counts active students, so Student links matter |
| GET | `leaderboard/ig-mentor/{id}/` | public | Lists mentors with an active, approved IG scope grant for that IG |
| GET | `leaderboard/campus-mentor/{id}/` | public | Same, for a campus |
| GET | `leaderboard/company-mentor/{id}/` | public | Same, for a verified company |

### Profile (30)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `dashboard/profile/` | owner | No |
| PATCH | `dashboard/profile/` | owner | No |
| GET | `dashboard/profile/user-profile/` | owner | Yes: shows `roles`, `role_verification` and `lead_enabler_verified`; the rank uses the Mentor or Enabler board |
| GET | `dashboard/profile/user-profile/{muid}/` | public profile | Same as above, for the subject |
| GET | `dashboard/profile/user-log/` | owner | No |
| GET | `dashboard/profile/user-log/{muid}/` | public profile | No |
| GET | `dashboard/profile/get-user-levels/` | owner | No |
| GET | `dashboard/profile/get-user-levels/{muid}/` | public profile | No |
| GET | `dashboard/profile/socials/` | owner | No |
| PUT | `dashboard/profile/socials/edit/` | owner | No |
| GET | `dashboard/profile/socials/{muid}/` | public profile | No |
| PUT | `dashboard/profile/share-user-profile/` | owner | No |
| POST | `dashboard/profile/change-password/` | owner | No |
| GET | `dashboard/profile/ig-edit/` | owner | No |
| PATCH | `dashboard/profile/ig-edit/` | owner | Grants and removes the caller's own `{IG name}` member labels |
| GET | `dashboard/profile/karma-feed/` | public | No |
| GET | `dashboard/profile/user-level-feed/` | owner | No |
| GET | `dashboard/profile/badges/{muid}` | public | No |
| GET | `dashboard/profile/cover-pic/` | owner | No |
| POST | `dashboard/profile/cover-pic/` | owner | No |
| DELETE | `dashboard/profile/cover-pic/` | owner | No |
| GET | `dashboard/profile/share-user-profile/` | owner | No (wave 4d) |
| GET | `dashboard/profile/share-user-profile/{uuid}/` | login; someone else's code only for a public profile of an active user | No (wave 4d) |
| PUT | `dashboard/profile/share-user-profile/{uuid}/` | owner: the caller's own uuid, any other is 403 | No (wave 4d) |
| GET | `dashboard/profile/qrcode-get/{uuid}/` | public | No (wave 4d) |
| GET | `dashboard/profile/rank/{muid}/` | public profile | Yes: `role` lists the subject's verified role titles; the rank uses the Mentor or Enabler board, as `user-profile/` (wave 4d) |
| GET | `dashboard/profile/permute/{muid}/` | public profile | No (wave 4d) |
| GET, POST | `dashboard/profile/userterm-approved/{muid}/` | owner: the caller's own muid, any other is 403 | No (wave 4d) |
| GET | `dashboard/profile/user-preferences/` | owner | No (wave 4d); `PATCH` answers 405 (W2-REG-1) |

The terms row is two operations. `cover-pic/` is served, and with the media worker set it stores covers in R2 ([ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md), wave 5); nginx keeps it on Django until the owner switches it.

### Catalog (wave 1, 15)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `dashboard/location/countries/list/` | public | No |
| GET | `dashboard/location/states/list/` | public | No |
| GET | `dashboard/location/zones/list/` | public | No |
| GET | `public/list/country/` | public | No |
| GET | `public/list/state/` | public | No |
| GET | `public/list/district/` | public | No |
| GET | `public/list/college/` | public | No |
| GET | `dashboard/college/` | public | No |
| GET | `dashboard/college/{id}/` | public | No |
| PATCH | `dashboard/college/change-college/` | login (owner) | Holders of a verified campus role (Campus Lead, Lead Enabler, Enabler, `{code} CampusIGLead`, `{code} CampusIGCoLead`) cannot change college; the department may change ([ADR 0028](../adr/0028-college-change-waits-for-campus-approval.md)) |
| GET | `dashboard/location/{level}/` | role: Admins (`location.view`) | No |
| GET | `dashboard/location/{level}/{id}/` | role: Admins (`location.view`) | No |
| POST | `dashboard/location/{level}/` | role: Admins (`location.create`) | No |
| PATCH | `dashboard/location/{level}/{id}/` | role: Admins (`location.edit`) | No |
| DELETE | `dashboard/location/{level}/{id}/` | role: Admins (`location.delete`) | No |

`{level}` is `countries`, `states`, `zones` or `districts`, so the five location rows are 20 operations. A caller without the permission gets 403 "You do not have the required role to access this page." before the body is parsed.

### Site (wave 1, 18)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `app/version/` | public | No |
| POST | `dashboard/coupon/verify-coupon/` | public, 10 a minute per client and per code | No |
| GET | `top100/leaderboard/` | public | No |
| GET | `public/campus-details/{college_code}/` | public, 60 a minute per client | Shows members' Campus Lead and execom role links |
| GET | `public/career-lab/ongoing/` | public | No |
| GET | `public/career-lab/previous/` | public | No |
| GET | `public/external/user/` | public, 100 a minute per client | No; private profiles answer as missing |
| GET | `public/global-count/` | public | Counts Mentor and Enabler role links, verified or not |
| GET | `public/gta-sandshore/` | public | No |
| GET | `public/list-ig/` | public | No |
| GET | `public/ig/list/` | public | No |
| GET | `public/ig/{pk}/` | public | No |
| GET | `public/jobs/` | public | No role; a logged-in viewer also sees their eligibility for each posting |
| GET | `public/leaderboard/top-100/` | public | Leaves out Mentor and Enabler role holders, verified or not |
| GET | `public/list-ig-top100/` | public | No |
| GET | `public/list/levels/` | public | No |
| GET | `public/profile-pic/{muid}/` | public | No |
| GET | `public/beat-test-count/` | public | No (wave 4d) |

### Events (wave 1, 3)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `public/events/` | public | No role; a logged-in viewer also sees events scoped to their verified organisations and their IGs (ADR 0030) |
| GET | `public/events/featured/` | public | Same |
| GET | `public/events/{id}/` | public | Same |

### Calendar (wave 1, 8)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `calendar/ig-mentor/{id}/sessions/` | public | Meeting links: verified Admins see all; the session's creator, requester and participants see theirs |
| GET | `calendar/campus-mentor/{id}/sessions/` | public | Same |
| GET | `calendar/company/{id}/sessions/` | public | Same |
| GET | `calendar/events/` | public | No role; a logged-in viewer also sees events scoped to their verified organisations and their IGs (ADR 0030) |
| GET | `calendar/ig/{id}/events/` | public | Same |
| GET | `calendar/campus/{id}/events/` | public | Same |
| GET | `calendar/company/{id}/events/` | public | Same |
| GET | `dashboard/calendar/events/` | public; a refused token is 403/1000 | Events as above; sessions only for a verified Mentor or an active mentor scope grant |

### Notify (wave 2, 29)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `notification/` | owner | No role; broadcasts reach the caller through verified organisation links, active LEARNER IG links and event links (an IG's mentors and leads do not get its broadcasts) |
| GET | `notification/unread-count/` | owner | Same |
| PATCH | `notification/read-all/` | owner | Same |
| PATCH | `notification/read/` | owner | Same |
| DELETE | `notification/delete/all/` | owner | Same |
| PATCH | `notification/{id}/read/` | owner | Same |
| PATCH | `notification/{id}/archive/` | owner | Same |
| DELETE | `notification/{id}/` | owner | Same |
| GET | `notification/broadcast/list/all/` | `team_notify.manage` | Admins or Push Notifications capability; everyone else 403 |
| POST | `notification/broadcast/create/` | `team_notify.manage` | Same; the actor's team roles go into the log row |
| PATCH | `notification/broadcast/update/id/{id}/` | `team_notify.manage` | Same; team announcements only (W2-NTF-25) |
| DELETE | `notification/broadcast/delete/id/{id}/` | `team_notify.manage` | Same; team announcements only |
| DELETE | `notification/broadcast/delete/all/` | `team_notify.manage` | Same; deletes team announcements only |
| POST | `notification/admin/broadcast/` | `team_notify.manage` | Same; at most 5 sends to everyone per sender in 24 hours |
| GET | `notification/activity-log/` | `team_notify.manage` | Same |
| POST | `push/devices/` | owner | No role; registering moves a token to the caller (W2-NTF-23); 10 active devices and 30 registrations an hour per account (W2-NTF-22) |
| DELETE | `push/devices/` | owner | No role; only the caller's own token |
| POST | `push/opened/` | owner | No role; only the caller's own deliveries |
| GET | `push/preferences/` | owner | No role |
| PATCH | `push/preferences/` | owner | No role |
| GET | `push/admin/config/` | `team_notify.manage` | Admins or Push Notifications capability; everyone else 403 |
| PATCH | `push/admin/config/` | `push_config.write` | Admins only; capability holders get 403 |
| GET | `push/admin/campaigns/` | `team_notify.manage` | Same as the config read |
| POST | `push/admin/campaigns/` | `team_notify.manage` | Same; the actor's team roles go into the log row |
| GET | `push/admin/campaigns/{id}/` | `team_notify.manage` | Same as the config read |
| POST | `push/admin/campaigns/{id}/cancel/`, `{id}/send/` | `team_notify.manage` | Same (`send`: wave 4d) |
| POST | `push/admin/test/` | `team_notify.manage` | Same; sends to the caller's own devices only (wave 4d) |
| GET | `push/admin/stats/` | `team_notify.manage` | Same |
| GET | `push/admin/audience-options/` | `team_notify.manage` | Same; lists private profiles too (W2-NTF-27, kept) |

### Tasks (wave 2, 30)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `dashboard/task/list-task-type/` | login | No (Q10; Django: staff, Company, Mentor, IG and cluster leads) |
| POST | `dashboard/task/list-task-type/` | role: Admins (`task.create_type`) | No |
| PUT | `dashboard/task/task-type/{id}/` | role: Admins (`task.edit_type`) | No |
| DELETE | `dashboard/task/task-type/{id}/` | role: Admins (`task.delete_type`) | No; a type in use is kept (W2-TSK-2) |
| GET | `dashboard/task/channel/`, `ig/`, `organization/`, `level/`, `task-types/` | login | No (Q10) |
| GET | `dashboard/task/events/` | role: Admins (`task.view_events`) | No |
| GET | `dashboard/task/` | role: Admins, Fellow, Associate (`task.view`) | No |
| POST | `dashboard/task/` | role: Admins, Fellow, Associate (`task.create`) | No |
| GET | `dashboard/task/active/`, `inactive/` | role: Admins, Fellow, Associate (`task.view`) | No |
| GET | `dashboard/task/{id}/` | role: Admins, Fellow, Associate (`task.view`) | No |
| PUT | `dashboard/task/{id}/` | role: Admins, Fellow, Associate (`task.edit`) | No |
| DELETE | `dashboard/task/{id}/` | role: Admins, Fellow, Associate (`task.delete`) | No |
| GET | `dashboard/task/pending/` | role: Admins (`task.review`), `{cluster} ClusterIGLead` | Cluster leads see the IG-lead tasks of their cluster's groups only |
| PATCH | `dashboard/task/{id}/review/` | role: Admins (`task.review`), `{cluster} ClusterIGLead` | Same; nobody reviews a task they created or requested |
| GET | `dashboard/ig/tasks/` | role: `{code} IGLead` | The tasks of the groups the caller leads |
| POST | `dashboard/ig/tasks/` | role: `{code} IGLead` | For the groups the caller leads |
| GET | `dashboard/ig/tasks/{id}/` | role: `{code} IGLead` | The task's group must be one the caller leads |
| PUT | `dashboard/ig/tasks/{id}/` | role: `{code} IGLead` | Same; approved tasks are not edited |
| PATCH | `dashboard/ig/tasks/{id}/` | role: `{code} IGLead` | Same |
| DELETE | `dashboard/ig/tasks/{id}/` | role: `{code} IGLead` | Same |
| GET | `dashboard/ig/tasks/{id}/history/` | role: `{code} IGLead`, Admins (`task.view_history`), `{cluster} ClusterIGLead` | Leads of the task's group, Admins, the leads of its cluster |
| GET | `dashboard/task/list/` | public; a refused token is 403/1000 | A login adds the caller's campus, groups and `completed` |
| GET | `dashboard/task/csv/`, `base-template/` | role: Admins, Fellow, Associate (`task.export`, `task.import`) | No (wave 4d) |
| POST | `dashboard/task/import/` | role: Admins, Fellow, Associate (`task.import`) | No (wave 4d) |

The reference-list row is five operations, `active/`, `inactive/` two and `csv/`, `base-template/` two, so the table holds 30. Titles match exactly (W2-TSK-22) and count only through a verified, active, unrevoked link (W2-TSK-23).

### Groups (wave 2, 22)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `dashboard/ig/` | login; `scope=lead`: role `{code} IGLead` | A group that is not active only for its managers and requester; emails for managers only (W2-IGA-49) |
| GET | `dashboard/ig/get/{pk}/` | role: Admins, IG Lead, `{code} IGLead`, `{cluster} ClusterIGLead` of its category | Emails for managers only; Django refused cluster leads (Q3) |
| GET | `dashboard/ig/list/` | public | No; no emails for anyone (Q15) |
| POST | `dashboard/ig/{pk}/join/` | login | No |
| DELETE | `dashboard/ig/{pk}/leave/` | login | No |
| GET | `dashboard/ig/request/` | role: Admins, Company (`ig.request`) | Admins see every request, others their own; emails for managers only |
| PATCH | `dashboard/ig/request/{pk}/` | role: Admins (`ig.review`) | No; only a requested group is reviewed (W2-IGA-11) |
| DELETE | `dashboard/ig/request/{pk}/` | role: Admins, Company (`ig.request`) | Admins cancel any request, others their own; only a requested group is cancelled (W2-IGA-11) |
| POST | `dashboard/ig/{pk}/activate/`, `deactivate/` | role: Admins, IG Lead (`ig.manage`) | No |
| POST | `dashboard/ig/` | role: Admins, IG Lead (`ig.manage`) | No |
| POST | `dashboard/ig/request/` | role: Admins, Company (`ig.request`) | No |
| PUT, PATCH | `dashboard/ig/{pk}/`, `dashboard/ig/get/{pk}/` | role: Admins, IG Lead, `{code} IGLead` | `{code} IGLead` changes content only, not name, code, category or leads (Q5); Django's PUT refused per-IG leads and its PATCH let them change everything (W2-IGA-22, -43) |
| DELETE | `dashboard/ig/{pk}/` | role: Admins (`ig.delete`) | No; Django also let IG Lead delete (Q4) |
| GET | `dashboard/ig/impact-projects/public/` | public | No; projects of active groups only (W2-IGA-58) |
| GET | `dashboard/ig/{ig_id}/impact-projects/` | login | Projects of a group that is not active only to those who see the group (W2-IGA-58) |
| POST | `dashboard/ig/{ig_id}/impact-projects/` | role: the group's managers | No; Django refused others with 400 (W2-IGA-4) |
| PATCH, DELETE | `dashboard/ig/{ig_id}/impact-projects/{project_id}/` | role: the group's managers | No |
| POST | `dashboard/ig/{ig_id}/impact-projects/{project_id}/image/` | role: the group's managers | No |
| GET | `dashboard/ig/csv/` | role: Admins (`ig.review`) | No; every group, with emails (wave 4d) |

The activate row is two operations, the edit row two (PUT on one path, PATCH on the other) and the project edit row two. Managers of a group are Admins, IG Lead and its `{code} IGLead`.

### Achievements (wave 2, 24)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `dashboard/achievement/list/` | login | No |
| GET | `dashboard/achievement/eligible/`, `progress/` | login | No; the caller's own standing |
| POST | `dashboard/achievement/claim/{id}/` | login | No; the caller's own claim |
| POST | `dashboard/achievement/issue-vc/` | login | No; the caller's own holding |
| GET | `dashboard/achievement/list/user/{muid}/` | public | No; a private profile reads as unknown (Q14) |
| POST | `dashboard/achievement/create/` | `achievement.create` | No |
| PUT | `dashboard/achievement/update/{id}/` | `achievement.edit` | No |
| DELETE | `dashboard/achievement/delete/{id}/` | `achievement.delete` | No; refused while anyone holds it (Q9) |
| GET | `dashboard/achievement/simulate/{muid}/`, `debug/{muid}/{id}/` | `achievement.view` | No |
| GET | `dashboard/achievement/rules/`, `rules/{id}/` | `achievement.view` | No |
| POST | `dashboard/achievement/rules/create/` | `achievement.create` | No |
| PATCH | `dashboard/achievement/rules/{id}/` | `achievement.edit` | No |
| POST | `dashboard/achievement/rules/{id}/activate/`, `deactivate/` | `achievement.edit` | No |
| POST | `dashboard/achievement/manual-issue/`, `revoke/` | `achievement.issue`, `achievement.revoke` | No; never on the caller's own achievements (Q13) |
| GET | `dashboard/achievement/audit/{muid}/`, `issued-log/` | `achievement.view` | No |
| POST | `dashboard/achievement/bulk-issue/` | `achievement.issue` | No; rows naming the caller are refused (Q13) |
| GET | `dashboard/achievement/bulk-issue/template/` | `achievement.issue` | No |
| POST | `dashboard/achievement/bulk-claim/` | the backend key (`Api-Key` equal to `BACKEND_API_KEY`), not a role | No (wave 4d) |

Every `achievement.*` action is verified Admins and holders of the `Achievement Management` capability. Rows naming two paths or two methods are two operations each.

### Users (wave 2, 24)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `dashboard/user/info/` | login | No; the caller's own account, capabilities from verified links only (W2-USR-16) |
| GET, PATCH | `dashboard/user/preferences/` | login | No; the caller's own flags |
| GET, POST | `dashboard/user/organization/`, `organization/list/` | login | No; the caller's own memberships, verified at once (Q2) |
| POST, PATCH | `dashboard/user/profile/update/` | login | No; the caller's own picture |
| GET | `dashboard/user/search/` | public | No (Q4) |
| GET | `dashboard/user/`, `csv/` | `user.manage` | No; every download is audited |
| GET | `dashboard/user/{user_id}/` | `user.manage` | No |
| PATCH | `dashboard/user/{user_id}/` | `user.manage` | No; never the caller's own roles (C1) |
| DELETE | `dashboard/user/{user_id}/` | `user.manage` | No; never the caller's own account or the system account (Q3) |
| GET | `dashboard/user/verification/`, `verification/csv/` | `role.verify` | No; every download is audited |
| PATCH, DELETE | `dashboard/user/verification/{link_id}/` | `role.verify` | No; never the caller's own links, nor Mentor, Company, Intern or Intern Lead links (W2-USR-10) |
| GET | `dashboard/user/unverified-org-links/` | `org_link.verify` | Admins see every pending link, a Campus Lead those of their own verified college |
| PATCH | `dashboard/user/unverified-org-links/{link_id}/` | `org_link.verify` | A Campus Lead verifies pending links of their own college only; taking a verification away is for Admins (W2-USR-20) |
| POST | `dashboard/user/forgot-password/`, `reset-password/verify-token/{token}/`, `reset-password/{token}/` | public | No |

A row with several methods or paths is one operation for each method on each path (the organisation row is four). The five method and path pairs Django routed that always failed answer 405 (W2-USR-1).

No wave 0 route is gated by a role. Wave 1 brings the first role-gated routes (location writes: Admins; community-partner writes: Admins, Associate, IG Lead, and per-IG leads for their own IG's partners) and the shared `platform::permission` check.

### Register lookups (wave 4d, 5)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| POST | `register/lc/user-validation/` | login; another user's muid needs verified Admins or the LC Reports capability | Yes: Admins and LC Reports holders may look up any active user |
| POST | `register/email-verification/` | public, 30 an hour per client | No |
| GET | `register/user-country/`, `user-state/`, `user-zone/` | public | No |

The other `register/` routes (signup, its lists and the onboarding steps, wave 2) are public or act on the caller's own data ([accounts](../modules/accounts/README.md)).

### Roles and organisations (wave 3, 35; wave 4, 19)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `dashboard/roles/`, `csv/` | `role.manage` | No |
| POST | `dashboard/roles/` | `role.manage` | No |
| PATCH, DELETE | `dashboard/roles/{roles_id}/` | `role.manage` | No; system roles keep their titles and are never deleted |
| GET | `dashboard/roles/user-role/{role_id}/`, `bulk-assign/{role_id}/` | `role.manage` | No |
| PATCH | `dashboard/roles/bulk-assign/{role_id}/` | `role.manage` | No; never the caller's own links, nor `Admins`, `Mentor` or `Company` |
| PUT | `dashboard/roles/bulk-assign/{role_id}/` | `role.manage` | No |
| POST | `dashboard/roles/bulk-assign/{role_id}/` | `role.manage` | No; never the caller, nor `Admins`, `Mentor` or `Company`; Intern and Intern Lead need an active team (wave 4) |
| POST, DELETE | `dashboard/roles/user-role/` | `role.manage` | No; never the caller's own roles; Intern, Intern Lead, Mentor and Company go through their modules (wave 4) |
| POST | `dashboard/roles/bulk-assign-excel/` | `role.manage` | No; `Admins` and Company rows are refused (wave 4) |
| GET | `dashboard/roles/base-template/` | `role.manage` | No (wave 4) |
| GET, POST | `dashboard/affiliation/` | `organisation.view`, `organisation.create` | No |
| PUT, DELETE | `dashboard/affiliation/{affiliation_id}/` | `organisation.edit`, `organisation.delete` | No |
| GET, POST | `dashboard/organisation/institutes/org/affiliation/show/`, `create/` | `organisation.view`, `organisation.create` | No |
| PUT, DELETE | `dashboard/organisation/institutes/org/affiliation/edit/{id}/`, `delete/{id}/` | `organisation.edit`, `organisation.delete` | No |
| GET | `dashboard/organisation/affiliation/list/` | `organisation.view` | No |
| GET | `dashboard/organisation/institutes/{org_type}/`, `{org_type}/{district_id}/` | public, 600 a minute per client | No |
| GET | `dashboard/organisation/institutes/{org_type}/csv/`, `info/{org_code}/`, `prefill/{org_code}/` | `organisation.export` (`csv/`), `organisation.view` | No |
| POST | `dashboard/organisation/institutes/create/` | `organisation.create` | No |
| PUT | `dashboard/organisation/institutes/edit/{org_code}/` | `organisation.edit` | No |
| DELETE | `dashboard/organisation/institutes/delete/{org_code}/` | `organisation.delete` | No; refused while anything uses the organisation |
| GET | `dashboard/organisation/departments/` | `organisation.view` | No |
| POST | `dashboard/organisation/departments/create/` | `organisation.create` | No |
| PUT | `dashboard/organisation/departments/edit/{department_id}/` | `organisation.edit` | No |
| DELETE | `dashboard/organisation/departments/delete/{department_id}/` | `organisation.delete` | No; refused while anything names the department |
| GET | `dashboard/organisation/verify/list/` | `organisation.verify` | No |
| POST | `dashboard/organisation/verify/{uorg_id}/` | `organisation.verify` | No; a College approval grants the requester the Student role |
| DELETE, PUT | `dashboard/organisation/institutes/edit/{org_code}/`, `delete/{org_code}/` (the second path of each) | `organisation.delete`, `organisation.edit` | No; as their twins |
| POST, GET, DELETE, PUT | `dashboard/organisation/departments/`, `create/`, `edit/{id}/`, `delete/{id}/` (the second path of each) | `organisation.create`, `organisation.view`, `organisation.delete`, `organisation.edit` | No; as their twins |
| GET, PATCH | `dashboard/organisation/merge_organizations/{organisation_id}/` | `organisation.merge` | No |
| POST | `dashboard/organisation/transfer/` | `organisation.transfer`: Admins, or the Manage Organization capability | No |
| POST | `dashboard/organisation/import/` | `organisation.import` | No |
| GET | `dashboard/organisation/base-template/` | `organisation.import` | No |
| GET | `protected/organisation/institutes/{organisation_type}/{district_name}/` | the `ORG_PARTNER_API_KEY` header key | No |
| GET | `protected/organisation/get-institutes/{district_name}/` | public, 600 a minute per client | No |

The method and path pairs Django routed that always failed answer 405 (W3-ROL-1, W3-ORG-1). Granting roles (`user-role/` POST and DELETE, `bulk-assign/{role_id}/` POST and PUT, `bulk-assign-excel/`, `base-template/`) is served (wave 4); no role route stays on Django. Organisation merges, `transfer/`, `import/` and `base-template/` are served (wave 4); the organisation karma routes answer 405 for every method (W3-ORG-2).

### Campus, zonal, district, enabler and home (wave 3, 73)

The caller's college is their newest verified College link; a zone or district is that college's (owner default Q-B1). Members are verified College links of active accounts, each person once.

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `dashboard/zonal/zonal-details/`, `top-districts/`, `student-level/`, `student-details/`, `student-details/csv/`, `college-details/`, `college-details/csv/` | `zonal.dashboard`, own zone | No |
| GET | `dashboard/district/district-details/`, `top-campus/`, `student-level/`, `student-details/`, `student-details/csv/`, `college-details/`, `college-details/csv/` | `district.dashboard`, own district | No |
| GET | `dashboard/enabler/home-summary/`, `reports/`, `campuses/`, `campuses/{campus_id}/review/` | `enabler.workspace`, own verified campuses | No |
| GET, POST, PATCH, DELETE | `dashboard/enabler/campuses/{campus_id}/notes/` | `enabler.workspace`, own notes | No |
| GET | `dashboard/campus/home-summary/`, `member-funnel/`, `circle-health/`, `recent-activity/` | login, own college | No |
| GET | `dashboard/campus/campus-list/`, `student-level/`, `student-level/{org_id}/`, `weekly-karma/`, `weekly-karma/{org_id}/` | login | No |
| GET | `dashboard/campus/campus-details/`, `student-details/`, `student-details/csv/`, `students/{muid}/activity/` | `campus.read` or an approved campus mentor, own college | No |
| GET | `dashboard/campus/{org_id}/`, `{org_id}/karma-by-cluster/`, `{org_id}/leaderboard/` | login, any college | Yes: the college's staff also see dates, graduation year, department and the alumni flag, and may filter and sort by them (owner default B-Q3) |
| PATCH | `dashboard/campus/change-student-type/{member_id}/` | `campus.manage`, own college | No |
| POST | `dashboard/campus/transfer-lead-role/`, `transfer-enabler-role/` | the college's Campus Lead (owner default B-Q2) | No |
| GET, POST | `dashboard/campus/transfer-ig-role/` | `campus.manage`, own college | No |
| GET, POST | `dashboard/campus/execom/`, `execom/roles/` | `campus.read` or campus mentor (GET), `campus.manage` (POST) | No; grants take directory titles or Enabler, never a fixed title or an IG pattern |
| GET | `dashboard/campus/execom/search/` | `campus.read` or campus mentor | No |
| DELETE | `dashboard/campus/execom/{member_id}/` | `campus.manage`, own college | No; execom-flagged links of current members only, never the Campus Lead or Lead Enabler |
| POST | `dashboard/campus/assign-mentor/` | `campus.manage`, own college | No |
| GET, POST | `dashboard/campus/ig-chapters/` | `campus.read` or campus mentor (GET), `campus.manage` (POST) | No |
| PATCH, DELETE | `dashboard/campus/ig-chapters/{chapter_id}/` | `campus.manage`, own college | No |
| POST, DELETE | `dashboard/campus/ig-chapters/{chapter_id}/join/`, `leave/` | login, a member of the chapter's college | No |
| GET | `dashboard/campus/igs/`, `igs/{ig_id}/members/`, `learning-circles/`, `learning-circles/{circle_id}/members/`, `events/`, `events/distribution/`, `analytics/karma-trend/`, `analytics/growth/` | `campus.read` or campus mentor, own college | No |
| PUT | `dashboard/campus/social-links/` | `campus.manage`, own college | No |
| DELETE | `dashboard/campus/social-links/{link_id}/` | `campus.manage`, own college | No |
| GET, PATCH | `dashboard/campus/showcase/` | `campus.read` or campus mentor (GET), `campus.manage` (PATCH) | No |
| GET | `dashboard/campus/sessions/list/` | login, with a verified college | Yes: Admins, the college's Campus Lead and Lead Enabler and its approved campus mentors see every status and meeting link |
| GET | `dashboard/home/learner/summary/`, `dashboard/home/learner/streak/` | login, own data | No |
| GET | `public/enablers/` | public, 60 a minute per client | No |

A refusal for a missing role is 403 with Django's text (owner default B-Q9; Django's campus staff check answered 400). The method and path pairs Django routed that always failed answer 405 (W3-CMP-1, W3-CMP-2), among them `dashboard/campus/student-list/`.

### Admin tools (wave 5a, 30)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET, POST | `dashboard/dynamic-management/dynamic-role/`, `dynamic-role/create/` | `capability.manage` | No; no new grant names a data role (W5-DYN-1) |
| PATCH, DELETE | `dashboard/dynamic-management/dynamic-role/update/{type_id}/`, `dynamic-role/delete/{type_id}/` | `capability.manage` | No; a re-point never names a data role (W5-DYN-1) |
| GET, POST | `dashboard/dynamic-management/dynamic-user/`, `dynamic-user/create/` | `capability.manage` | No |
| PATCH, DELETE | `dashboard/dynamic-management/dynamic-user/update/{type_id}/`, `dynamic-user/delete/{type_id}/` | `capability.manage` | No |
| GET | `dashboard/dynamic-management/types/`, `roles/` | `capability.manage` (Django: login, owner default A-Q5) | No |
| GET | `dashboard/error-log/`, `tab/`, `graph/`, `{log_name}/`, `view/{log_name}/` | `error_log.view` | No |
| PATCH | `dashboard/error-log/patch/{error_id}/` (also without the slash) | `error_log.edit` | No |
| POST | `dashboard/error-log/clear/{log_name}/` | `error_log.clear` (Django: Admins, Fellow or Tech Team, owner default A-Q2) | No |
| GET | `dashboard/task-report/` | `task_report.view` | No |
| PUT | `dashboard/task-report/{report_id}/` | `task_report.edit` | No |
| GET | `dashboard/discord-moderator/tasklist/`, `pendingcounts/`, `leaderboard/` | `discord.moderate` | No |

Rows naming two paths or two methods are two operations each. The method and path pairs Django routed that always failed answer 405 (W5-DYN-3, W5-ERR-5, W5-TRP-1, W5-TRP-3).

### Short links (wave 5a, 9)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| GET | `url-shortener/list/`, `create/` | `short_link.view` | No |
| POST | `url-shortener/list/`, `create/` | `short_link.create` | No |
| PUT | `url-shortener/edit/{url_id}/`, `delete/{url_id}/` | `short_link.edit` | No |
| DELETE | `url-shortener/edit/{url_id}/`, `delete/{url_id}/` | `short_link.delete` | No |
| GET | `url-shortener/get-analytics/{url_id}/` | `short_link.view` | No |

Rows naming two paths or two methods are two operations each. The method and path pairs Django routed that always failed answer 405 (W5-URL-3).

### Integrations (wave 5b, 11)

| Method | Path | Access | Roles change the answer? |
|---|---|---|---|
| POST | `integrations/kkem/login/` | anyone; the password login limit per client, shared with `auth/user-authentication/` | No |
| POST | `integrations/kkem/authorization/` | login, the caller's own account only; 5 an hour per user | No |
| GET | `integrations/kkem/user/status/{enc}/`, `user/{enc}/` | anyone; 30 a minute per client | No |
| GET | `integrations/kkem/users/`, `users/{muid}/`, `hackathon-stats/` | the KKEM partner key | No |
| POST | `integrations/qseverse/issue-vc/` | login; built from an achievement the caller holds | No |
| GET | `integrations/qseverse/connected-users/search` | login, the caller's own μID only | No |
| GET | `integrations/qseverse/connected-users/`, `qs-credentials/` | `achievement.view` | No |

Rows naming two or three paths are that many operations. `kkem/authorization/{token}/` and the other method on `kkem/authorization/` answer 405 (W5-KKM-8, -9); the Wadhwani routes answer the JSON 404 ([ADR 0020](../adr/0020-wadhwani-is-retired.md)).

### Permissions

Handlers ask for these names, never for a role title ([ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md)). The table is `platform::permission::RULES`; a unit test fails when this list and the code differ. Grants come from verified, active role links in the database that are not revoked (Django ignored `revoked_at`, W2-TSK-23), matched exactly (case and accents count).

| Permission | Granted to | Django check it copies |
|---|---|---|
| `location.view` | Admins (everywhere) | api/dashboard/location/location_views.py `@role_required([ADMIN])` |
| `location.create` | Admins (everywhere) | api/dashboard/location/location_views.py `@role_required([ADMIN])` |
| `location.edit` | Admins (everywhere) | api/dashboard/location/location_views.py `@role_required([ADMIN])` |
| `location.delete` | Admins (everywhere) | api/dashboard/location/location_views.py `@role_required([ADMIN])` |
| `community_partner.create` | Admins (everywhere), Associate (everywhere), IG Lead (everywhere), `{code} IGLead` (that IG only) | api/dashboard/community_partner/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD])`; per-IG leads by ADR 0032 |
| `community_partner.edit` | Admins (everywhere), Associate (everywhere), IG Lead (everywhere), `{code} IGLead` (that IG only) | api/dashboard/community_partner/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD])`; per-IG leads by ADR 0032 |
| `community_partner.delete` | Admins (everywhere), Associate (everywhere), IG Lead (everywhere), `{code} IGLead` (that IG only) | api/dashboard/community_partner/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD])`; per-IG leads by ADR 0032 |
| `team_notify.manage` | Admins (everywhere), holders of the `Push Notifications` capability (everywhere) | api/notification and api/push `@capability_required(PUSH_NOTIFICATIONS)` |
| `push_config.write` | Admins (everywhere) | api/push/views.py `@verified_role_required([ADMINS])` on config `patch` |
| `task.view` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `task.create` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `task.edit` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `task.delete` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `task.import` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `task.export` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `task.view_events` | Admins (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN])`; review and history `is_admin_user` |
| `task.create_type` | Admins (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN])`; review and history `is_admin_user` |
| `task.edit_type` | Admins (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN])`; review and history `is_admin_user` |
| `task.delete_type` | Admins (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN])`; review and history `is_admin_user` |
| `task.review` | Admins (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN])`; review and history `is_admin_user` |
| `task.view_history` | Admins (everywhere) | api/dashboard/task/dash_task_view.py `@role_required([ADMIN])`; review and history `is_admin_user` |
| `ig.request` | Admins (everywhere), Company (everywhere) | api/dashboard/ig/dash_ig_view.py `@role_required([ADMIN, COMPANY])` on request `get`, `post`, `delete` |
| `ig.review` | Admins (everywhere) | api/dashboard/ig/dash_ig_view.py `@role_required([ADMIN])` on request `patch` |
| `ig.manage` | Admins (everywhere), IG Lead (everywhere) | api/dashboard/ig/dash_ig_view.py `@role_required([ADMIN, IG_LEAD])` on create, activate and deactivate |
| `ig.delete` | Admins (everywhere) | api/dashboard/ig/dash_ig_view.py `@role_required([ADMIN, IG_LEAD])` on delete (owner ruling Q4: Admins only) |
| `achievement.view` | Admins (everywhere), holders of the `Achievement Management` capability (everywhere) | api/dashboard/achievement/achievement_views.py `@capability_required(ACHIEVEMENT_MANAGEMENT)` |
| `achievement.create` | Admins (everywhere), holders of the `Achievement Management` capability (everywhere) | api/dashboard/achievement/achievement_views.py `@capability_required(ACHIEVEMENT_MANAGEMENT)` |
| `achievement.edit` | Admins (everywhere), holders of the `Achievement Management` capability (everywhere) | api/dashboard/achievement/achievement_views.py `@capability_required(ACHIEVEMENT_MANAGEMENT)` |
| `achievement.delete` | Admins (everywhere), holders of the `Achievement Management` capability (everywhere) | api/dashboard/achievement/achievement_views.py `@capability_required(ACHIEVEMENT_MANAGEMENT)` |
| `achievement.issue` | Admins (everywhere), holders of the `Achievement Management` capability (everywhere) | api/dashboard/achievement/achievement_views.py `@capability_required(ACHIEVEMENT_MANAGEMENT)` |
| `achievement.revoke` | Admins (everywhere), holders of the `Achievement Management` capability (everywhere) | api/dashboard/achievement/achievement_views.py `@capability_required(ACHIEVEMENT_MANAGEMENT)` |
| `user.manage` | Admins (everywhere) | api/dashboard/user/dash_user_views.py `@role_required([ADMIN])` on the user list, `csv/` and `<user_id>/` |
| `role.verify` | Admins (everywhere) | api/dashboard/user/dash_user_views.py `@verified_role_required([ADMIN])` on `verification/` |
| `org_link.verify` | Admins (everywhere), Campus Lead (everywhere) | api/dashboard/user/dash_user_views.py `@role_required([ADMIN, CAMPUS_LEAD])` on `unverified-org-links/`; a Campus Lead acts on their own college |
| `zonal.dashboard` | Zonal Campus Lead (everywhere) | api/dashboard/zonal/zonal_views.py `@role_required([ZONAL_CAMPUS_LEAD])`; the zone is the caller's verified college's |
| `district.dashboard` | District Campus Lead (everywhere) | api/dashboard/district/district_views.py `@role_required([DISTRICT_CAMPUS_LEAD])`; the district is the caller's verified college's |
| `campus.read` | Campus Lead (everywhere), Lead Enabler (everywhere), Enabler (everywhere) | api/dashboard/campus `campus_staff_required` (Campus Lead, Lead Enabler, Enabler, approved Campus Mentor); own verified college |
| `campus.manage` | Campus Lead (everywhere), Lead Enabler (everywhere) | api/dashboard/campus `@role_required([CAMPUS_LEAD, LEAD_ENABLER])`; own verified college; the lead transfers are the Campus Lead's |
| `enabler.workspace` | Enabler (everywhere), Lead Enabler (everywhere) | api/dashboard/enabler/enabler_views.py `@role_required([ENABLER, LEAD_ENABLER])` |
| `role.manage` | Admins (everywhere) | api/dashboard/roles/dash_roles_views.py `@role_required([ADMIN])` |
| `organisation.view` | Admins (everywhere) | api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])` |
| `organisation.create` | Admins (everywhere) | api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])` |
| `organisation.edit` | Admins (everywhere) | api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])` |
| `organisation.delete` | Admins (everywhere) | api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])` |
| `organisation.import` | Admins (everywhere) | api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])` |
| `organisation.export` | Admins (everywhere) | api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])` |
| `organisation.verify` | Admins (everywhere) | api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])` |
| `organisation.merge` | Admins (everywhere) | api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])` |
| `organisation.transfer` | Admins (everywhere), holders of the `Manage Organization` capability (everywhere) | api/dashboard/organisation/organisation_views.py `TransferAPI` `@capability_required(MANAGE_ORGANIZATION)` |
| `event.create` | Admins (everywhere), Campus Lead (everywhere), IG Lead (everywhere), Zonal Campus Lead (everywhere), District Campus Lead (everywhere), Company (everywhere), Enabler (everywhere), Lead Enabler (everywhere), `{code} IGLead` (that IG only) | api/dashboard/events/manage_views.py `MANAGEABLE_ROLES` and titles ending `IGLead`; Mentor by its approved scopes (checked in the handler, not by this rule) and `CampusIGLead` titles in the handler |
| `event.review` | Admins (everywhere) | api/dashboard/events/admin_views.py `@role_required([ADMIN])` |
| `event.view_any` | Admins (everywhere) | api/dashboard/events manage_views.py, public_views.py, collaborator and co-owner views: `RoleType.ADMIN` passes every manager check |
| `event.manage_any` | Admins (everywhere) | api/dashboard/events manage_views.py, public_views.py, collaborator and co-owner views: `RoleType.ADMIN` passes every manager check |
| `event.organise_as_mulearn` | Admins (everywhere), Enabler (everywhere), Lead Enabler (everywhere) | api/dashboard/events/meta_views.py organizer options: `can_create_as_admin` for Admins, Enabler, Lead Enabler |
| `event.organise_any` | Admins (everywhere) | api/dashboard/events/manage_views.py `_validate_campus_event_ownership`: Admins skip it |
| `catalog.create` | Admins (everywhere) | api/dashboard/skill, category and channels `@role_required([ADMIN])` |
| `catalog.edit` | Admins (everywhere) | api/dashboard/skill, category and channels `@role_required([ADMIN])` |
| `catalog.delete` | Admins (everywhere) | api/dashboard/skill, category and channels `@role_required([ADMIN])` |
| `settings.manage` | Admins (everywhere) | api/dashboard/feature/feature_views.py `@role_required([ADMIN])` |
| `problem_statement.admin` | Admins (everywhere) | api/dashboard/problem_statement/manage_views.py `role_guarded([ADMIN])` |
| `company.workspace` | Company (everywhere) | Company role checks (`role_guarded([COMPANY])` and others); the verified company is checked in the handler |
| `company.view` | Admins (everywhere) | api/dashboard/company/company_views.py `@role_required([ADMIN])` |
| `company.verify` | Admins (everywhere) | api/dashboard/company/company_views.py `@role_required([ADMIN])` |
| `company.review_sponsorship` | Admins (everywhere) | api/dashboard/company/company_views.py `@role_required([ADMIN])` |
| `company.deactivate` | Admins (everywhere) | api/dashboard/company/company_views.py `@role_required([ADMIN])` |
| `mentor.workspace` | Mentor (everywhere) | api/dashboard/mentor `@role_required([MENTOR])`; the grants are checked in the handler (`mentors::scopes`) |
| `mentor.activity` | Campus Lead (everywhere), Lead Enabler (everywhere) | api/dashboard/mentor/mentor_views.py `MentorActivityListAPI` `@role_required([MENTOR, CAMPUS_LEAD, LEAD_ENABLER])`; mentors through `mentor.workspace` |
| `mentor.view` | Admins (everywhere) | api/dashboard/mentor admin_views.py and mentor_views.py `@role_required([ADMIN])` and `RoleType.ADMIN in fetch_role` |
| `mentor.verify` | Admins (everywhere) | api/dashboard/mentor admin_views.py and mentor_views.py `@role_required([ADMIN])` and `RoleType.ADMIN in fetch_role` |
| `mentor.verify_session` | Admins (everywhere) | api/dashboard/mentor admin_views.py and mentor_views.py `@role_required([ADMIN])` and `RoleType.ADMIN in fetch_role` |
| `mentor.assign` | Admins (everywhere) | api/dashboard/mentor admin_views.py and mentor_views.py `@role_required([ADMIN])` and `RoleType.ADMIN in fetch_role` |
| `mentor.revoke` | Admins (everywhere) | api/dashboard/mentor admin_views.py and mentor_views.py `@role_required([ADMIN])` and `RoleType.ADMIN in fetch_role` |
| `mentor.deactivate` | Admins (everywhere) | api/dashboard/mentor admin_views.py and mentor_views.py `@role_required([ADMIN])` and `RoleType.ADMIN in fetch_role` |
| `media_content.create` | Admins (everywhere), Associate (everywhere), IG Lead (everywhere), Zonal Campus Lead (everywhere), District Campus Lead (everywhere) | api/dashboard/media_content/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD, ZONAL_CAMPUS_LEAD, DISTRICT_CAMPUS_LEAD])` |
| `media_content.edit` | Admins (everywhere), Associate (everywhere), IG Lead (everywhere), Zonal Campus Lead (everywhere), District Campus Lead (everywhere) | api/dashboard/media_content/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD, ZONAL_CAMPUS_LEAD, DISTRICT_CAMPUS_LEAD])` |
| `media_content.delete` | Admins (everywhere), Associate (everywhere), IG Lead (everywhere), Zonal Campus Lead (everywhere), District Campus Lead (everywhere) | api/dashboard/media_content/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD, ZONAL_CAMPUS_LEAD, DISTRICT_CAMPUS_LEAD])` |
| `media_content.import` | Admins (everywhere), Associate (everywhere), IG Lead (everywhere), Zonal Campus Lead (everywhere), District Campus Lead (everywhere) | api/dashboard/media_content/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD, ZONAL_CAMPUS_LEAD, DISTRICT_CAMPUS_LEAD])` |
| `media_content.export` | Admins (everywhere), Associate (everywhere), IG Lead (everywhere), Zonal Campus Lead (everywhere), District Campus Lead (everywhere) | api/dashboard/media_content/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD, ZONAL_CAMPUS_LEAD, DISTRICT_CAMPUS_LEAD])` |
| `media_content.announce` | Admins (everywhere), `{code} IGLead` (that IG only), holders of the `Push Notifications` capability (everywhere) | api/dashboard/media_content/views.py `_can_announce_globally` (`request_has_capability(PUSH_NOTIFICATIONS)`); Office Hours also by a `{code} IGLead` of every tagged IG (owner default H-Q3) |
| `comic.manage` | Admins (everywhere) | api/muComics `JWTUtils.fetch_role` Admins checks (genres, comic create); creator and editor checks also pass (owner defaults H-Q5, H-Q8) |
| `comic.moderate` | Comic Admin (everywhere), Admins (everywhere) | api/muComics/comment/admin_views.py `role_required(["Comic Admin"])`; Admins added (owner default H-Q4) |
| `intern.self` | Intern (everywhere) | api/dashboard/intern `@role_required([INTERN])` (timesheets, monthly reviews, overview, tasks, leave, team members); the handler adds the working membership |
| `intern.board` | Intern (everywhere), Admins (everywhere) | api/dashboard/intern leaderboard_views.py and team_views.py `InternTeamListAPI` `@role_required([INTERN, ADMIN])` |
| `intern.minutes_read` | Intern (everywhere), Intern Lead (everywhere), Admins (everywhere) | api/dashboard/intern/minutes/minutes_views.py `get` `@role_required([INTERN, INTERN_LEAD, ADMIN])`; members read their own team only (F-Q4) |
| `intern.manage` | Admins (everywhere), Intern Lead (everywhere) | api/dashboard/intern/minutes writes `INTERN_LEAD_ROLES` and manage-interns `MANAGE_ROLES` `[ADMIN, INTERN_LEAD]`; a Lead acts on their own team only (`caller_team_id`) |
| `intern.admin` | Admins (everywhere) | api/dashboard/manage-interns `@role_required([ADMIN])` and the handlers' `RoleType.ADMIN` branches |
| `career_lab.view` | Admins (everywhere), Associate (everywhere) | api/dashboard/career_lab/career_lab_views.py `@role_required([ADMIN, ASSOCIATE])` |
| `career_lab.create` | Admins (everywhere), Associate (everywhere) | api/dashboard/career_lab/career_lab_views.py `@role_required([ADMIN, ASSOCIATE])` |
| `career_lab.edit` | Admins (everywhere), Associate (everywhere) | api/dashboard/career_lab/career_lab_views.py `@role_required([ADMIN, ASSOCIATE])` |
| `career_lab.delete` | Admins (everywhere), Associate (everywhere) | api/dashboard/career_lab/career_lab_views.py `@role_required([ADMIN, ASSOCIATE])` |
| `career_lab.import` | Admins (everywhere), Associate (everywhere) | api/dashboard/career_lab/career_lab_views.py `@role_required([ADMIN, ASSOCIATE])` |
| `career_lab.export` | Admins (everywhere), Associate (everywhere) | api/dashboard/career_lab/career_lab_views.py `@role_required([ADMIN, ASSOCIATE])` |
| `capability.manage` | Admins (everywhere) | api/dashboard/dynamic_management/dynamic_management_view.py `@verified_role_required([ADMIN])`; the `types/` and `roles/` dropdowns too (owner default A-Q5) |
| `error_log.view` | Admins (everywhere), Fellow (everywhere), Tech Team (everywhere) | api/dashboard/error_log/error_view.py `@role_required([ADMIN, FELLOW, TECH_TEAM])` |
| `error_log.edit` | Admins (everywhere), Fellow (everywhere), Tech Team (everywhere) | api/dashboard/error_log/error_view.py `@role_required([ADMIN, FELLOW, TECH_TEAM])` |
| `error_log.clear` | Admins (everywhere) | api/dashboard/error_log/error_view.py `ClearErrorLogAPI` `@role_required([ADMIN, FELLOW, TECH_TEAM])` (owner default A-Q2: Admins only) |
| `discord.moderate` | Admins (everywhere), holders of the `Discord Moderation` capability (everywhere) | api/dashboard/discord_moderator/discord_mod_views.py `@capability_required(DISCORD_MODERATION)` |
| `task_report.view` | Admins (everywhere), Fellow (everywhere) | api/dashboard/task_report/views.py `RoleRequired([ADMIN, FELLOW])` |
| `task_report.edit` | Admins (everywhere), Fellow (everywhere) | api/dashboard/task_report/views.py `RoleRequired([ADMIN, FELLOW])` |
| `voucher.view` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/karma_voucher/karma_voucher_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`; `base-template/` too (owner default B-Q5) |
| `voucher.create` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/karma_voucher/karma_voucher_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`; `base-template/` too (owner default B-Q5) |
| `voucher.edit` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/karma_voucher/karma_voucher_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`; `base-template/` too (owner default B-Q5) |
| `voucher.delete` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/karma_voucher/karma_voucher_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`; `base-template/` too (owner default B-Q5) |
| `voucher.import` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/karma_voucher/karma_voucher_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`; `base-template/` too (owner default B-Q5) |
| `voucher.export` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/dashboard/karma_voucher/karma_voucher_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`; `base-template/` too (owner default B-Q5) |
| `short_link.view` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/url_shortener/url_shortener_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `short_link.create` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/url_shortener/url_shortener_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `short_link.edit` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/url_shortener/url_shortener_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |
| `short_link.delete` | Admins (everywhere), Fellow (everywhere), Associate (everywhere) | api/url_shortener/url_shortener_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])` |

A `{code} IGLead` who deletes a community partner that is also linked to IGs they do not lead takes it off their own IGs only; the partner stays on the others ([ADR 0032](../adr/0032-ig-leads-edit-their-own-igs-partners.md), owner 2026-12-19).

A capability is a grant an Admin gives on the dashboard's dynamic management page: to one user (`dynamic_user`) or to everyone holding a role (`dynamic_role`, the role verified, active and not revoked). `platform::capability` reads both and caches them for 60 seconds under Django's `dynamic_access:version` key; its writes (`capability.manage`, wave 5a) audit every grant, re-point and revoke and bump the key once they commit. A refusal on a capability rule uses Django's other text, "You do not have permission to access this resource."

Data roles (`Student` and interest-group member labels) grant no permission; a test checks the table never uses them. No new capability grant may name one either (W5-DYN-1); grants that already exist keep working. `Enabler` grants `campus.read` and `enabler.workspace` since wave 3, as Django's checks do, and `Mentor` grants `mentor.workspace` and nothing else since wave 4b; what a mentor may act on comes from their active grants on approved applications (`mentors::scopes`) ([ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md), amended 2026-12-25).

## 2. Django: access kind per module

1,158 operations: 1,157 DRF operations from the URL resolver (Launchpad excluded) plus the media file route. 17 more are duplicate patterns that never resolve. "500" counts operations whose handler signature does not match the URL, so they fail after the access check. Each wave answers 405 or a proper error for these.

| Module | Ops | public | login | owner | role | org | scope | capability | service | 500 |
|---|---|---|---|---|---|---|---|---|---|---|
| auth | 4 | 4 | | | | | | | | |
| calendar | 8 | 8 | | | | | | | | |
| common (`public/`) | 24 | 20 | | | | | | 4 | | |
| dashboard/achievement | 24 | 1 | 4 | 1 | | | | 17 | 1 | |
| dashboard/affiliation | 8 | | 2 | | 6 | | | | | 4 |
| dashboard/campus | 57 | | 6 | | 42 | 9 | | | | 8 |
| dashboard/career_lab | 9 | 2 | | | 7 | | | | | |
| dashboard/category | 10 | | 2 | | 8 | | | | | 4 |
| dashboard/channels | 8 | | 2 | | 6 | | | | | 4 |
| dashboard/college | 3 | 2 | 1 | | | | | | | |
| dashboard/community_partner | 5 | 2 | | | 3 | | | | | |
| dashboard/company | 84 | 5 | 9 | 5 | 10 | 55 | | | | 3 |
| dashboard/coupon | 1 | 1 | | | | | | | | |
| dashboard/discord_moderator | 3 | | | | | | | 3 | | |
| dashboard/district | 7 | | | | 7 | | | | | |
| dashboard/dynamic_management | 34 | | 2 | | 32 | | | | | 16 |
| dashboard/enabler | 8 | | | | 8 | | | | | |
| dashboard/error_log | 9 | | | | 9 | | | | | 2 |
| dashboard/events | 54 | 7 | 16 | 18 | 11 | 2 | | | | |
| dashboard/feature | 4 | | 2 | | 2 | | | | | |
| dashboard/home | 2 | | 2 | | | | | | | |
| dashboard/ig | 33 | 3 | 7 | | 23 | | | | | 8 |
| dashboard/intern (incl. manage-interns) | 93 | | | | 93 | | | | | 10 |
| dashboard/karma_voucher | 19 | | 1 | | 18 | | | | | 8 |
| dashboard/learningcircle | 61 | 3 | 24 | 34 | | | | | | 12 |
| dashboard/location | 35 | 3 | | | 32 | | | | | 12 |
| dashboard/media_content | 22 | 8 | | | 14 | | | | | |
| dashboard/mentor | 73 | 1 | 11 | 2 | 58 | | 1 | | | 5 |
| dashboard/organisation | 56 | 2 | 1 | | 50 | | | 3 | | 20 |
| dashboard/problem_statement | 25 | 2 | 6 | | 17 | | | | | |
| dashboard/profile | 32 | 9 | 21 | 2 | | | | | | 1 |
| dashboard/projects | 22 | | 11 | 11 | | | | | | 8 |
| dashboard/referral | 2 | | 2 | | | | | | | |
| dashboard/roles | 30 | | | | 30 | | | | | 12 |
| dashboard/skill | 7 | | 4 | | 3 | | | | | |
| dashboard/task | 29 | 1 | | | 28 | | | | | 6 |
| dashboard/task_report | 5 | | | | 5 | | | | | 2 |
| dashboard/user | 38 | 4 | 9 | | 25 | | | | | 6 |
| dashboard/zonal | 7 | | | | 7 | | | | | |
| donate | 5 | 5 | | | | | | | | |
| hackathon | 42 | | | | 42 | | | | | 13 |
| integrations | 19 | 13 | 3 | | | | | | 3 | 2 |
| leaderboard | 9 | 9 | | | | | | | | |
| media | 3 | | | | 1 | | | | 2 | |
| media file route (`/muback-media/`) | 1 | 1 | | | | | | | | |
| mobile_app | 1 | 1 | | | | | | | | |
| muComics | 52 | 7 | 15 | 23 | 7 | | | | | |
| notification | 15 | | 5 | 3 | | | | 7 | | |
| protected | 2 | 1 | | | | | | | 1 | |
| push | 13 | | 4 | 1 | 1 | | | 7 | | |
| register | 22 | 17 | 5 | | | | | | | |
| schema | 1 | | | | | | | | 1 | |
| top100_coders | 1 | 1 | | | | | | | | |
| url_shortener | 17 | | | | 17 | | | | | 8 |
| **Total** | **1,158** | **143** | **177** | **100** | **622** | **66** | **1** | **41** | **8** | **174** |

## 3. Django: operations each role reaches, by module

A count is the number of non-public operations that list the role, alone or among others. Capability operations count for Admins, who pass every capability check. A blank means the role reaches nothing there by being that role (it may still reach `login` or `owner` operations).

| Module | Admins | Fellow | Associate | Tech Team | Comic Admin | Zonal CL | District CL | Campus Lead | Lead Enabler | Enabler | IG Lead | `{code} IGLead` | `{code} CampusIGLead` | Mentor | Company | Intern | Intern Lead |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| common | 4 | | | | | | | | | | | | | | | | |
| dashboard/achievement | 17 | | | | | | | | | | | | | | | | |
| dashboard/affiliation | 6 | | | | | | | | | | | | | | | | |
| dashboard/campus | 1 | | | | | | | 43 | 43 | 20 | | | | | | | |
| dashboard/career_lab | 7 | | 7 | | | | | | | | | | | | | | |
| dashboard/category | 8 | | | | | | | | | | | | | | | | |
| dashboard/channels | 6 | | | | | | | | | | | | | | | | |
| dashboard/community_partner | 3 | | 3 | | | | | | | | 3 | | | | | | |
| dashboard/company | 8 | | | | | | | 2 | | | | 2 | | | | | |
| dashboard/discord_moderator | 3 | | | | | | | | | | | | | | | | |
| dashboard/district | | | | | | | 7 | | | | | | | | | | |
| dashboard/dynamic_management | 32 | | | | | | | | | | | | | | | | |
| dashboard/enabler | | | | | | | | | 8 | 8 | | | | | | | |
| dashboard/error_log | 9 | 9 | | 9 | | | | | | | | | | | | | |
| dashboard/events | 32 | | | | | 4 | 4 | 7 | 3 | 3 | 1 | 4 | 4 | 4 | 4 | | |
| dashboard/feature | 2 | | | | | | | | | | | | | | | | |
| dashboard/ig | 23 | | | | | | | | | | 14 | 6 | | | 6 | | |
| dashboard/intern | 56 | | | | | | | | | | | | | | | 42 | 47 |
| dashboard/karma_voucher | 18 | 18 | 18 | | | | | | | | | | | | | | |
| dashboard/location | 32 | | | | | | | | | | | | | | | | |
| dashboard/media_content | 14 | | 14 | | | 14 | 14 | | | | 14 | | | | | | |
| dashboard/mentor | 16 | | | | | | | 1 | 1 | | | 1 | | 42 | | | |
| dashboard/organisation | 53 | | | | | | | | | | | | | | | | |
| dashboard/problem_statement | 9 | | | | | | | | | | | | | | 8 | | |
| dashboard/roles | 30 | | | | | | | | | | | | | | | | |
| dashboard/skill | 3 | | | | | | | | | | | | | | | | |
| dashboard/task | 28 | 15 | 15 | | | | | | | | | | | 7 | 7 | | |
| dashboard/task_report | 5 | 5 | | | | | | | | | | | | | | | |
| dashboard/user | 25 | | | | | | | 4 | | | | | | | | | |
| dashboard/zonal | | | | | | 7 | | | | | | | | | | | |
| hackathon | 42 | | | | | | | | | | | | | | | | |
| media | 1 | | | | | | | | | | 1 | | | | 1 | | |
| muComics | 11 | | | | 2 | | | | | | | | | | | | |
| notification | 7 | | | | | | | | | | | | | | | | |
| push | 8 | | | | | | | | | | | | | | | | |
| register | 1 | | | | | | | | | | | | | | | | |
| url_shortener | 17 | 17 | 17 | | | | | | | | | | | | | | |
| **Total** | **537** | **64** | **74** | **9** | **2** | **25** | **25** | **57** | **55** | **31** | **33** | **13** | **4** | **53** | **26** | **42** | **47** |

No other role reaches any operation by role ([learners-and-labels.md](learners-and-labels.md)).

## 4. Django: how access works in each module

| Module | Rule |
|---|---|
| auth | Public proxies to the authserver. Ported to Rust ([identity](../modules/identity/README.md)). |
| register | Signup and lookup lists are public. Domain and end-goal selection act on the caller's own data. LC user validation: own muid, or the LC Reports capability. |
| leaderboard | Public. Ported to Rust ([leaderboard](../modules/leaderboard/README.md)). |
| calendar, top100, mobile_app, donate | Public. A token narrows the dashboard calendar to the caller's IGs and campus. Meeting links are shown only to participants and Admins. |
| common (`public/`) | Mostly public. LC report and enrollment exports need the LC Reports capability. |
| integrations | Partner endpoints need the partner token; the Wadhwani endpoints are retired and will not be ported ([ADR 0020](../adr/0020-wadhwani-is-retired.md)); others are public. |
| url_shortener | Admins, Fellow or Associate. |
| hackathon | Admins. Organiser links only filter lists. |
| notification, push | Own data needs a login. Broadcasts, campaigns and the activity log need the Push Notifications capability; push config needs Admins. |
| muComics | Reading needs a login. Genre and comic create: Admins. Edit: the creator or an editor contributor. Delete, publish and archive: the creator. Comment moderation: Comic Admin. Ported to Rust ([comics](../modules/comics/README.md)): Admins also pass the creator-only steps and moderate (H-Q4, H-Q5). |
| media | Upload grants follow the upload purpose's rule: an IG image needs the IG editor check for its group, or `ig.manage`/`ig.request` everywhere without a target; `user_cover` is the caller's own. The internal endpoints need the media service key. Ported in wave 5 (`crates/site/src/media/`). |
| dashboard/user | Admin tools: Admins. Org-link verification: Admins, or a Campus Lead for their own college. Self-service needs a login. Search, forgot-password and reset-password are public. |
| dashboard/roles | Admins. Grants, verification and removal never act on the caller's own links. |
| dashboard/dynamic_management | Admins. The dropdowns need a login. |
| dashboard/profile | Own data needs a login. Profile-by-muid reads are public profiles. Ported to Rust: account deletion in wave 2 ([ADR 0012](../adr/0012-account-deletion-is-soft-delete.md)), the share, rank, permute, QR, preference and terms routes in wave 4d ([ADR 0013](../adr/0013-keep-share-rank-permute-qrcode-routes.md); `PATCH user-preferences/` answers 405, W2-REG-1). nginx keeps `cover-pic/` on Django until covers move to R2 ([ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md)). |
| dashboard/task | CRUD: Admins, Fellow or Associate. Dropdowns add Company and Mentor. Task types and the approval queue: Admins. `list/` is public. |
| dashboard/task_report | Admins or Fellow. |
| dashboard/karma_voucher | Admins, Fellow or Associate. |
| dashboard/campus | Reads: Campus Lead, Lead Enabler, Enabler, or an active campus-mentor grant. Writes: Campus Lead or Lead Enabler. Scoped to the caller's college. |
| dashboard/enabler | Enabler or Lead Enabler, for colleges the caller is linked to. |
| dashboard/zonal, dashboard/district | Zonal or District Campus Lead, for the zone or district of the caller's college. |
| dashboard/college | Lists are public. `change-college` needs a login. |
| dashboard/location | CRUD: Admins. The three dropdown lists are public. |
| dashboard/organisation | Admins, except public institute lists and capability-gated karma operations (Manage Organization). |
| dashboard/affiliation | Reads need a login; writes need Admins. |
| dashboard/ig | Create, edit, delete, activate: Admins or IG Lead. Per-IG edit: also that IG's `{code} IGLead`. Requests: Admins or Company. Join and leave need a login. |
| dashboard/learningcircle | No platform roles. Creator, lead or member checks. Several lists are public. |
| dashboard/intern | Self-service: Intern, on their own records, with a working membership. Manage-interns: Admins or Intern Lead (own team). Rust (`crates/interns`) serves the `intern/` routes (part 1) and the `manage-interns/` routes (part 2); the nine method and path pairs Django always failed on answer 405. |
| dashboard/mentor | Mentor side: the Mentor role and an active mentor record. Admin side: Admins. Verification depends on the tier. |
| dashboard/company | Admin endpoints: Admins. The rest: company owner, co-admins or company mentors, in three tiers. |
| dashboard/problem_statement | Company side: the Company role and company ownership. Admin side: Admins. Lists are public. |
| dashboard/career_lab | Admins or Associate. The two public lists are public. |
| dashboard/events | Manage rights: creator, co-owners, the company's owner, co-admins or mentors; `event.view_any` and `event.manage_any` (Admins) on every event. Approval stages each have their own rule. Public lists are public. |
| dashboard/achievement | Own data needs a login. Admin operations need the Achievement Management capability. Bulk claim needs the service key. |
| dashboard/media_content, dashboard/community_partner | Reads are public. Writes: Admins, Associate or IG Lead (media also Zonal and District Campus Lead). Media content is ported to Rust ([media_content](../modules/media_content/README.md)). |
| dashboard/projects | Login, with member and ownership checks. |
| dashboard/category, skill, feature, channels | Reads need a login; writes need Admins. |
| dashboard/error_log | Admins, Fellow or Tech Team. |
| dashboard/discord_moderator | The Discord Moderation capability. |
| dashboard/home, dashboard/referral | Login, on the caller's own data. |
| dashboard/coupon | Public. |

The confidential roles audit lists, for each module, where Django's checks are missing or weaker than this table implies. Each wave enforces the rule in this table and records the difference as a fixed latent bug.
