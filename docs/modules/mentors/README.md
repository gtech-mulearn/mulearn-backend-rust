# Mentors (`crates/mentors`)

The mentors module serves mentor applications and their review, the one grant and the one revoke of mentor scopes, the Admin assignment and deactivation, the mentor profile (private and public), the persona switch, the scope overview, and the company mentor routes. It ports the part of `api/dashboard/mentor/` that lives in `mentor_views.py`, `admin_views.py`, `analytics_views.py` and `persona_views.py`, the public availability read, and `CompanyMentor*` in `api/dashboard/company/company_views.py`, with their serializers.

Part 2 adds mentor sessions, their participants, availability slots, student session requests, task proposals and opportunities (`session_views.py`, `participant_views.py`, `availability_views.py`, `student_requests_views.py`, `task_views.py` and `opportunity_views.py`). The `roles/` routes that grant and remove Mentor (served since wave 4c, `crates/roles/src/grant/mentor.rs`) call `grant::approve` and `revoke::revoke_all`. The Celery expiry jobs move in wave 5.

## Routes

Mentor paths are under `/api/v1/dashboard/mentor/`, company mentor paths under `/api/v1/dashboard/company/mentor/`. Rows marked "company" are under the second prefix. 33 operations in part 1, 38 in part 2. Every other method on these paths answers 405 in the envelope (`Method "X" not allowed.`).

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| POST | `register/` | login | `MentorRegistrationAPI.post` | the new application |
| GET | `register/` | login | `MentorRegistrationAPI.get` | the caller's open application |
| PATCH | `register/` | login, own application pending or rejected | `MentorRegistrationAPI.patch` | the application |
| GET | `status/` | login | `MentorStatusAPI.get` | the caller's applications, newest first |
| POST | `change-company/` | `mentor.workspace`, an approved `COMPANY_MENTOR` application | `MentorChangeCompanyAPI.post` | the new pending application |
| GET, PATCH | `{mentor_id}/preferred-igs/` | `mentor.workspace`, own approved application | `MentorPreferredIgAPI` | the groups / the change request |
| GET | `list/`, `roster/`, `change-requests/`, `detail/{mentor_id}/` | `mentor.view` | `MentorListAPI`, `MentorRosterAPI`, `MentorChangeRequestListAPI`, `MentorDetailAPI` | `{data, pagination}` / the application |
| PATCH | `verify/{mentor_id}/` | `mentor.verify` (Admins), the IG leads of every requested group (`IG_MENTOR`), the owner or an accepted co-admin of the verified company (`COMPANY_MENTOR`) | `MentorVerifyAPI.patch` | message |
| GET | `{mentor_id}/grants/` | `mentor.view`, or a manager of the application's verified company | `MentorScopeGrantListAPI.get` | the grants |
| DELETE | `{mentor_id}/grants/{grant_id}/` | `mentor.revoke`, or a manager of the application's verified company | `MentorScopeGrantRevokeAPI.delete` | message |
| POST | `admin/assign/` | `mentor.assign` | `AdminAssignMentorAPI.post` | `{assigned_user_muids}` |
| DELETE | `admin/assign/{user_muid}/` | `mentor.revoke` | `AdminAssignMentorAPI.delete` | message |
| GET | `admin/deactivated/` | `mentor.view` | `MentorDeactivatedListAPI.get` | `{data, pagination}` |
| POST | `admin/deactivate/{user_mentor_id}/`, `admin/reactivate/{user_mentor_id}/` | `mentor.deactivate` | `MentorDeactivationAPI.post`, `MentorReactivationAPI.post` | message |
| GET, PATCH | `profile/` | `mentor.workspace` | `MentorProfileAPI` | the profile |
| GET | `profile/completion/` | `mentor.workspace` | `MentorProfileCompletionAPI.get` | the percentage and missing fields |
| GET | `activity/` | `mentor.workspace` or `mentor.activity` | `MentorActivityListAPI.get` | the activity feed |
| GET | `analytics/personal/` | `mentor.workspace` | `MentorPersonalAnalyticsAPI.get` | session, hours and rating figures |
| GET | `overview/` | login, at least one scope | `MentorOverviewAPI.get` | `{scopes: [{scope_type, scope_id, scope_name, metrics}]}` |
| GET | `persona/current/` | login | `PersonaCurrentAPI.get` | the active persona and scopes |
| GET | `persona/status/` | `mentor.workspace` | `PersonaStatusAPI.get` | the stored persona |
| POST | `persona/switch/` | `mentor.workspace` | `PersonaSwitchAPI.post` | the new persona |
| GET | `public/profile/{mentor_id}/`, `public/availability/{mentor_id}/` | login | `MentorPublicProfileAPI.get`, `MentorPublicAvailabilityAPI.get` | the public page / the slots |
| POST | company `nominate/` | the owner or an accepted co-admin of a verified company | `CompanyMentorNominateAPI.post` | the approved application |
| POST | company `apply/` | login, not the company's own people | `CompanyMentorApplyAPI.post` | the pending application |
| GET | company `list/` | the owner or an accepted co-admin | `CompanyMentorListAPI.get` | `{data, pagination}` |

Part 2. "Active mentor" is `mentor.workspace` and an active mentor profile; a missing or deactivated profile answers a true 403.

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| POST | `session/create/` | active mentor, a scope on the entity | `MentorSessionCreateAPI.post` | the session (a weekly series answers the first and its `child_session_ids`) |
| GET | `session/list/`, `session/list/{session_id}/` | `mentor.workspace`, own sessions | `MentorSessionListAPI` | `{data, pagination}` / the session |
| PATCH, DELETE | `session/update/{session_id}/` | active mentor, own SCHEDULED session (DELETE: not COMPLETED) | `MentorSessionUpdateAPI` | the session / message; a delete tells the participants ("Session Cancelled") |
| POST | `session/complete/{session_id}/` | active mentor, own SCHEDULED session that has started | `MentorSessionCompleteAPI.post` | the session |
| GET | `session/available/` | login, the session's audience | `AvailableSessionListAPI.get` | `{data, pagination}`; every meeting link with `mentor.view_session_links`, else only to joined users |
| GET | `session/admin/list/` | `mentor.view` | `AdminSessionListAPI.get` | `{data, pagination}` |
| PATCH | `session/admin/verify/{session_id}/` | `mentor.verify_session` | `AdminSessionVerifyAPI.patch` | the session |
| POST | `session/participation/join/{session_id}/` | login, the session's audience | `SessionJoinAPI.post` | message |
| GET | `session/participant/history/` | login | `UserSessionHistoryAPI.get` | `{data, pagination}` |
| POST | `session/participant/add/{session_id}/` | active mentor, own session | `MentorAddParticipantAPI.post` | the link |
| GET | `session/participant/list/{session_id}/` | `mentor.workspace`, own session | `MentorParticipantListAPI.get` | `{data, pagination}` |
| PATCH | `session/participant/update/{link_id}/` | active mentor, own session | `MentorParticipantUpdateAPI.patch` | the link |
| PATCH | `session/participant/feedback/{session_id}/` | login, an ATTENDED MENTEE link | `ParticipantFeedbackAPI.patch` | the link |
| GET, POST | `availability/` | `mentor.workspace` / active mentor | `MentorAvailabilitySlotAPI` | own slots `{data, pagination}` / the slot |
| GET, PATCH, DELETE | `availability/{slot_id}/` | `mentor.workspace` / active mentor, own slot | `MentorAvailabilitySlotAPI` | the slot / message |
| POST | `session/student/request/` | login | `StudentSessionRequestAPI.post` | the REQUESTED session |
| GET | `session/student/my-requests/` | login | `StudentSessionRequestListAPI.get` | `{data, pagination}` |
| GET | `session/student-requests/` | `mentor.workspace`, requests for the caller's scopes | `MentorStudentRequestListAPI.get` | `{data, pagination}` |
| PATCH | `session/student-requests/{session_id}/verify/` | active mentor, a scope on the group | `MentorStudentRequestVerifyAPI.patch` | the session |
| GET | `tasks/ig-dropdown/` | `mentor.workspace` | `MentorIGDropdownAPI.get` | the groups the caller mentors |
| GET, POST | `tasks/` | `mentor.workspace` / active mentor, a scope on the group | `MentorTaskListCreateAPI` | own proposals `{data, pagination}` / the proposal |
| GET, PUT, DELETE | `tasks/{task_id}/` | `mentor.workspace` / active mentor, own proposal still pending | `MentorTaskDetailAPI` | the proposal / message |
| GET, POST | `opportunities/` | `mentor.workspace` / active mentor, a grant on the group or organisation | `IgOpportunityListCreateAPI` | managed opportunities `{data, pagination}` / the DRAFT |
| GET | `opportunities/public/` | anyone, 60 a minute per client | `PublicIgOpportunityListAPI.get` | PUBLISHED, not ended, `{data, pagination}` |
| GET, PATCH, DELETE | `opportunities/{opportunity_id}/` | `mentor.workspace`, a current scope on it (PATCH: active) | `IgOpportunityDetailAPI` | the opportunity / message; DELETE archives |
| POST | `opportunities/{opportunity_id}/publish/`, `close/` | active mentor, a current scope on it | `IgOpportunityPublishAPI`, `IgOpportunityCloseAPI` | message |

Two method and path pairs always failed in Django with a 500 and are not served: `DELETE admin/assign/` (#16) and `POST admin/assign/{user_muid}/` (#17) answer 405 (W4-MEN-1). So do the three availability pairs that always failed: `PATCH availability/`, `DELETE availability/` and `POST availability/{slot_id}/`.

Every part 2 body is checked like Django's serializers: a key the serializer does not declare answers 400 with `{key: ["Unknown field."]}` before any field is read. Ids, owners and audit fields sent by the client are refused this way, never stored (W4-MEN-38).

## Session audience

- An IG session is for the group's learners (an active IG link), a campus session for the members of its College, a company session for the company's verified members and its mentors (owner ruling D-Q6). Others never list or join it.
- `session/available/` lists SCHEDULED sessions that have not ended and are not deleted, whose author is not a deactivated mentor (owner ruling Q5). A deactivated mentor's existing sessions are otherwise untouched.
- Joining takes the session row lock: the seat count, the capacity and the one seat per user are checked in that transaction, so parallel joins never overbook. A second join of the same user answers Django's 400.
- A COMPLETED session cannot be deleted. Deleting a SCHEDULED one tells its participants.
- A mentor's slots may not overlap: same weekday and zone, overlapping times and dates, checked under the mentor's row lock (W4-MEN-37).

## Scope model

- **The role opens the workspace, the scopes say where.** `mentor.workspace` (the Mentor role) gates the mentor routes. What a mentor may act on is `scopes::of(user)`: the active grants of the user's approved applications, and nothing else (W4-MEN-9). Other crates read the same rows through `scopes::ACTIVE_GRANTS`.
- Tiers: `IG_MENTOR` (one grant per interest group), `CAMPUS_MENTOR` (a grant on a College organisation), `COMPANY_MENTOR` (a grant on the company's organisation) and `MENTOR` (no scope id).
- A campus mentor's campus is the grant only: no College link is written (owner ruling Q4). A company mentor gets a verified link to the company's organisation.
- Mentor is no longer a data role (owner ruling Q1, ADR 0021 item 4): it grants `mentor.workspace` only. `activity/` is also open to Campus Leads and Lead Enablers (`mentor.activity`).
- Deactivation (`user_mentor.is_active = 0`) keeps grants and the role, but the public profile and availability answer "not found", the persona cannot switch to mentor, and `persona/current/` shows no scopes (owner ruling Q5).

## Grant and revoke

- **One grant** (`grant::approve`, owner ruling Q2), used by verify, the Admin assignment, company nomination and the roles routes: the application becomes `APPROVED` with the requested groups stored on it (`[]` is stored as null, Django's `ig_ids if ig_ids else None`; verify keeps the stored `preferred_ig_ids` as they are through `grant::approve_as_stored`), the tier's older approval is superseded, the grant is written or reactivated, the profile is created when missing, the Mentor role link is set verified and active, the MENTOR IG links are reconciled, and a company mentor gets the organisation link.
- **One revoke** (`revoke::revoke`), used by the grant revoke, the Admin revoke, supersede and the roles routes: under the application's row lock it writes `GRANT_REVOKED`, deactivates the grants, releases groups no other approved application claims, drops the Mentor role link when no approval remains, moves a mentor persona on a lost scope back to learner, and writes a `MENTOR_REVOKE` audit row.
- **`GRANT_REVOKED` is final** (owner ruling Q3). The applicant cannot edit it and no one can approve it again; a new grant needs a new application or an Admin assignment. Supersede writes `GRANT_REVOKED` with the note "Affiliation changed and this application was superseded on {date}. Replaced by {id}.".
- The IG grant reconcile reads the application's grants once and changes them by key, so an approval never locks the grants of another mentor of the same group.
- Times Django set from `get_current_utc_time()` (application, grant and session approval times) are stored in whole seconds, as Django stored them.
- An approval may not take a user past five interest groups across tiers. A company mentor approval is refused while the user has an open application to a job of that company.

## Differences from Django

| Bug | Change |
|---|---|
| W4-MEN-1 | `DELETE admin/assign/` and `POST admin/assign/{user_muid}/` answer 405, not 500 |
| W4-MEN-2 | Fixed (details in the confidential notes) |
| W4-MEN-3 | Fixed (details in the confidential notes) |
| W4-MEN-4 | Every removal ends `GRANT_REVOKED` through one revoke (owner ruling Q3) |
| W4-MEN-5 | A grant repairs the Mentor role link: verified, active, not revoked |
| W4-MEN-7 | Assignment takes the newest matching application, stores the requested groups on it and reconciles links and grants from that list |
| W4-MEN-8 | Fixed (details in the confidential notes; owner ruling Q4) |
| W4-MEN-9 | Every scope read uses the active grants of approved applications |
| W4-MEN-10 | A deactivated mentor's public profile and availability answer 404 (owner ruling Q5) |
| W4-MEN-12 | `change-company/` is for company mentors only, and the organisation must be a Company |
| W4-MEN-14 | Personal analytics leave deleted sessions out |
| W4-MEN-19 | Overview pending reviews count undecided submissions; company figures count verified links; `karma_earned` stays 0 (owner ruling Q7) |
| W4-MEN-20 | `status/` names the application's own organisation or null, in one query |
| W4-MEN-21 | Profile and application creation run under the user's row lock |
| W4-MEN-22 | A LinkedIn value on `PATCH register/` creates the socials row with its creator (500 before) |
| W4-MEN-26 | A switch sets `last_persona_switched_at` and writes a `PERSONA_SWITCH` audit row; a revoke resets a lost mentor persona |
| W4-MEN-27 | An `IG_MENTOR` application needs 1 to 5 groups |
| W4-MEN-28 | A grant revoke locks the application row |
| W4-MEN-29 | `persona/status/` writes nothing |
| W4-MEN-31 | Callers who may not decide an application or read its grants get the refusal before the application is looked up |
| W4-MEN-32 | Admin and IG-lead notices go to verified, active, unrevoked links only |
| W4-MEN-33 | LinkedIn values are capped at the socials column width (60) and answer 400 when longer |
| W4-MEN-34 | One Admin assignment names at most 1000 users |
| W4-MEN-35 | A company mentor application's `about` and `reason` over 1000 characters answer 400 |
| W4-MEN-36 | Notice buttons and titles are cut to the column widths, so a decision is never lost (Django's over-long buttons failed the insert and rolled the decision back while answering 200) |
| W4-MEN-10 (part 2) | A deactivated mentor's sessions leave `session/available/`, and their opportunities leave the public list |
| W4-MEN-11 | Managing an opportunity needs a current grant on its group or organisation; having created it is not enough |
| W4-MEN-13 | Completion is one transaction, refused before the start; a span under a minute records no minutes |
| W4-MEN-14 (part 2) | A COMPLETED session cannot be deleted; participant lists and history leave deleted sessions out |
| W4-MEN-15 | Fixed (details in the confidential notes) |
| W4-MEN-16 | Participant rows name the entity of every session kind |
| W4-MEN-17 | Feedback needs the caller's own MENTEE link |
| W4-MEN-18 | A slot edit checks the group as a create does |
| W4-MEN-23 | Fixed (details in the confidential notes) |
| W4-MEN-24 | Proposal hashtags and karma follow the tasks module's rules; the pending check compares the status in SQL. Without `sortBy`, `tasks/` lists newest first, then by id, as the company task list (W4-COM-22); Django used primary-key order (a uuid, so no order a user can see) |
| W4-MEN-30 | Session create checks that the entity exists for its kind, that the start is in the future and that `max_participants` is at least 1 |
| W4-MEN-37 | Overlapping slots of one mentor are refused |
| W4-MEN-38 | Unknown body keys answer 400 on every part 2 write, as Django's serializer guard does |
| W4-MEN-39 | `public/availability/{mentor_id}/` lists slots by weekday, start time, then id (Django: no order) |
| W4-COM-20 | A nomination sets the Mentor role link verified and active |
| W4-COM-37 | A company mentor application tells the owner once, through the typed notice (Django's legacy notice never fit the button column and was never written) |
| D-Q2 | Every Mentor role link change (verify, Admin assign, revoke, nomination) queues one Discord `user-role update` for the user after the commit; Django sent none |

W4-MEN-6 belongs to the roles routes.

## Notes

- `OPPORTUNITY_POST` (an opportunity created or published) was already in the `system_audit_log.action_type` ENUM; Rust adds it as `Action::OpportunityPost`.
- New refusal texts: "This session has already ended.", "A completed session cannot be deleted.", "A session cannot be marked completed before it starts.", "This user is not eligible to join this session.", "This slot overlaps another of your active slots." and "Opportunity start time must be before end time.".
- Not ported: the Celery session reminders and request expiry (wave 5).
- `MENTOR_REVOKE` is a new `system_audit_log.action_type` value; it needs a db-scripts alter on the `rust-migration` branch before release.
- The overview cache is Rust-owned (`mentor_dash_scope:{type}:{id}`, 15 minutes, in process).
