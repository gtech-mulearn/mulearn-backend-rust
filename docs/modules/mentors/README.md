# Mentors, part 1 (`crates/mentors`)

The mentors module serves mentor applications and their review, the one grant and the one revoke of mentor scopes, the Admin assignment and deactivation, the mentor profile (private and public), the persona switch, the scope overview, and the company mentor routes. It ports the part of `api/dashboard/mentor/` that lives in `mentor_views.py`, `admin_views.py`, `analytics_views.py` and `persona_views.py`, the public availability read, and `CompanyMentor*` in `api/dashboard/company/company_views.py`, with their serializers.

Part 2 (sessions, participants, availability writes, opportunities, task proposals and student requests) is still on Django. The `roles/` routes that grant and remove Mentor are still on Django; when they move (wave 4c) they call `grant::approve` and `revoke::revoke`. The Celery expiry jobs move in wave 5.

## Routes

Mentor paths are under `/api/v1/dashboard/mentor/`, company mentor paths under `/api/v1/dashboard/company/mentor/`. Rows marked "company" are under the second prefix. 33 operations. Every other method on these paths answers 405 in the envelope (`Method "X" not allowed.`).

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| POST | `register/` | login | `MentorRegistrationAPI.post` | the new application |
| GET | `register/` | login | `MentorRegistrationAPI.get` | the caller's open application |
| PATCH | `register/` | login, own application pending or rejected | `MentorRegistrationAPI.patch` | the application |
| GET | `status/` | login | `MentorStatusAPI.get` | the caller's applications, newest first |
| POST | `change-company/` | `mentor.workspace`, an approved `COMPANY_MENTOR` application | `MentorChangeCompanyAPI.post` | the new pending application |
| GET, PATCH | `{mentor_id}/preferred-igs/` | `mentor.workspace`, own approved application | `MentorPreferredIgAPI` | the groups / the change request |
| GET | `list/`, `roster/`, `change-requests/`, `detail/{mentor_id}/` | `mentor.admin` | `MentorListAPI`, `MentorRosterAPI`, `MentorChangeRequestListAPI`, `MentorDetailAPI` | `{data, pagination}` / the application |
| PATCH | `verify/{mentor_id}/` | an Admin, the IG leads of every requested group (`IG_MENTOR`), the owner or an accepted co-admin of the verified company (`COMPANY_MENTOR`) | `MentorVerifyAPI.patch` | message |
| GET | `{mentor_id}/grants/` | `mentor.admin`, or a manager of the application's verified company | `MentorScopeGrantListAPI.get` | the grants |
| DELETE | `{mentor_id}/grants/{grant_id}/` | as the grant list | `MentorScopeGrantRevokeAPI.delete` | message |
| POST | `admin/assign/` | `mentor.admin` | `AdminAssignMentorAPI.post` | `{assigned_user_muids}` |
| DELETE | `admin/assign/{user_muid}/` | `mentor.admin` | `AdminAssignMentorAPI.delete` | message |
| GET | `admin/deactivated/` | `mentor.admin` | `MentorDeactivatedListAPI.get` | `{data, pagination}` |
| POST | `admin/deactivate/{user_mentor_id}/`, `admin/reactivate/{user_mentor_id}/` | `mentor.admin` | `MentorDeactivationAPI.post`, `MentorReactivationAPI.post` | message |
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

Two method and path pairs always failed in Django with a 500 and are not served: `DELETE admin/assign/` (#16) and `POST admin/assign/{user_muid}/` (#17) answer 405 (W4-MEN-1).

## Scope model

- **The role opens the workspace, the scopes say where.** `mentor.workspace` (the Mentor role) gates the mentor routes. What a mentor may act on is `scopes::of(user)`: the active grants of the user's approved applications, and nothing else (W4-MEN-9). Other crates read the same rows through `scopes::ACTIVE_GRANTS`.
- Tiers: `IG_MENTOR` (one grant per interest group), `CAMPUS_MENTOR` (a grant on a College organisation), `COMPANY_MENTOR` (a grant on the company's organisation) and `MENTOR` (no scope id).
- A campus mentor's campus is the grant only: no College link is written (owner ruling Q4). A company mentor gets a verified link to the company's organisation.
- Mentor is no longer a data role (owner ruling Q1, ADR 0021 item 4): it grants `mentor.workspace` only. `activity/` is also open to Campus Leads and Lead Enablers (`mentor.activity`).
- Deactivation (`user_mentor.is_active = 0`) keeps grants and the role, but the public profile and availability answer "not found", the persona cannot switch to mentor, and `persona/current/` shows no scopes (owner ruling Q5).

## Grant and revoke

- **One grant** (`grant::approve`, owner ruling Q2), used by verify, the Admin assignment, company nomination and the roles routes: the application becomes `APPROVED` with the requested groups stored on it, the tier's older approval is superseded, the grant is written or reactivated, the profile is created when missing, the Mentor role link is set verified and active, the MENTOR IG links are reconciled, and a company mentor gets the organisation link.
- **One revoke** (`revoke::revoke`), used by the grant revoke, the Admin revoke, supersede and the roles routes: under the application's row lock it writes `GRANT_REVOKED`, deactivates the grants, releases groups no other approved application claims, drops the Mentor role link when no approval remains, moves a mentor persona on a lost scope back to learner, and writes a `MENTOR_REVOKE` audit row.
- **`GRANT_REVOKED` is final** (owner ruling Q3). The applicant cannot edit it and no one can approve it again; a new grant needs a new application or an Admin assignment. Supersede writes `GRANT_REVOKED` with the note "Affiliation changed and this application was superseded on {date}. Replaced by {id}.".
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
| W4-COM-20 | A nomination sets the Mentor role link verified and active |

W4-MEN-6, -15 and -23 belong to the roles routes and part 2.

## Notes

- `MENTOR_REVOKE` is a new `system_audit_log.action_type` value; it needs a db-scripts alter on the `rust-migration` branch before release.
- The overview cache is Rust-owned (`mentor_dash_scope:{type}:{id}`, 15 minutes, in process).
