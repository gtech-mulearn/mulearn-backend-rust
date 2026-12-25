# Companies, part 1 (`crates/companies`)

The companies module serves company registration and review, the company profile (private and public), co-admins, job postings and job applications. It ports the part of `api/dashboard/company/` that lives in `company_views.py` and `job_views.py`, with their serializers. The public job board `jobs/all/` is served by `site::jobs` (see [site/](../site/README.md)).

Part 2 (mentors, the talent directory, analytics, feedback, collaborations, interest-group sponsorship, event templates, company tasks and the career lab) is still on Django.

## Routes

Every path is under `/api/v1/dashboard/company/`. 40 operations (39 here and `jobs/all/` in `site`). Every other method on these paths answers 405 in the envelope (`Method "X" not allowed.`).

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| POST | `register/` | login | `company_views.py::CompanyRegistrationAPI.post` | the new company |
| PATCH | `register/` | login, own registration not yet verified | `CompanyRegistrationAPI.patch` | the company |
| GET | `status/` | login | `CompanyStatusAPI.get` | the caller's company with `company_id` |
| GET | `profile/` | an actor of a verified company | `CompanyProfileAPI.get` | the company detail |
| PATCH | `profile/` | the owner | `CompanyProfileAPI.patch` | the company detail |
| GET | `profile/public/{slug}/` | public (cached, limited) | `PublicCompanyProfileAPI.get` | the public page |
| GET | `profile/public/{slug}/jobs/` | public (cached, limited) | `job_views.py::PublicCompanyJobListAPI.get` | `{data, pagination}` |
| GET | `summary/` | `company.admin` | `CompanyAdminSummaryAPI.get` | counts |
| GET | `list/` | `company.admin` | `CompanyListAPI.get` | `{data, pagination}` |
| GET | `{company_id}/` | `company.admin` | `CompanyDetailAPI.get` | the detail with the review fields |
| PATCH | `verify/{company_id}/` | `company.admin` | `CompanyVerifyAPI.patch` | the company |
| POST | `deactivate/` | the owner | `CompanyDeactivateAPI.post` | message |
| POST | `{company_id}/deactivate/` | `company.admin` | `CompanyAdminDeactivateAPI.post` | message |
| POST | `{company_id}/reactivate/` | `company.admin` | `CompanyReactivateAPI.post` | message |
| POST | `admin-link/` | the owner | `CompanyAdminLinkCreateAPI.post` | the link |
| GET | `admin-link/list/` | the owner or a co-admin | `CompanyAdminLinkListAPI.get` | links |
| GET | `admin-link/invitations/` | login | `CompanyAdminLinkMyInvitationsAPI.get` | the caller's pending invitations |
| POST | `admin-link/{link_id}/respond/` | the invitee | `CompanyAdminLinkAcceptAPI.post` | message |
| DELETE | `admin-link/{link_id}/leave/` | the co-admin | `CompanyAdminLinkLeaveAPI.delete` | message |
| DELETE | `admin-link/{link_id}/` | the owner | `CompanyAdminLinkRevokeAPI.delete` | message |
| GET, POST | `jobs/` | an actor | `CompanyJobAPI.get`, `.post` | `{data, pagination}` / the job |
| GET | `jobs/pending/` | the owner or a co-admin | `CompanyPendingJobListAPI.get` | `{data, pagination}` |
| GET, PATCH, DELETE | `jobs/{job_id}/` | an actor (see the jobs table) | `CompanyJobDetailAPI` | the job / message |
| POST | `jobs/{job_id}/approve/`, `reject/`, `request-changes/` | the owner or a co-admin | `CompanyJobApproveAPI`, `CompanyJobRejectAPI`, `CompanyJobRequestChangesAPI` | the job |
| POST | `jobs/{job_id}/view/` | public | `TrackJobViewAPIView.post` | message |
| GET | `jobs/{job_id}/analytics/` | an actor who may read the job | `CompanyJobEngagementAnalyticsAPIView.get` | figures |
| POST | `jobs/{job_id}/apply/`, `jobs/{job_id}/applications/` | login, not suspended, not the company's own people | `JobApplicationAPI.post` (both mounts, owner ruling Q10) | the application |
| GET | `jobs/{job_id}/apply/`, `jobs/{job_id}/applications/` | the owner, a co-admin, or a mentor for their own job | `JobApplicationAPI.get` (both mounts) | `{data, pagination}` |
| GET | `applications/me/` | login | `UserAppliedJobsAPI.get` | `{data, pagination}` |
| PATCH | `applications/{app_id}/status/` | the owner or a co-admin | `ApplicationStatusAPI.patch` | the application |
| DELETE | `applications/{app_id}/withdraw/` | the applicant | `UserApplicationWithdrawAPI.delete` | message |
| PATCH | `applications/{app_id}/resubmit/` | the applicant | `UserApplicationResubmitAPI.patch` | the application |
| GET | `jobs/all/` | public | `PublicJobAPI.get` (alias of `site` `public/jobs/`) | `{data, pagination}` |

None of these routes had a method and path pair that always failed in Django, so no Django-served pair answers 405.

## Behaviour

### Who acts for a company (owner ruling Q3)

- A user acts for a **verified** company that they own, that they hold an accepted co-admin link to, or that they hold a `COMPANY_MENTOR` grant on (through the company's organisation). The order is: the owned company, then the accepted links (newest answer first), then the grants of approved applications (newest first, an active mentor's before an inactive one's).
- An optional `company_id` query parameter (spaces trimmed) picks one company from that set. An id outside the set finds nothing.
- A mentor whose `user_mentor` row is inactive gets 403 "Your mentor account is deactivated. Please contact an administrator." on every staff route.
- Job routes act for the job's company. A job of another company answers the same 404 as an unknown job.

### Lifecycle (owner rulings Q4, Q5)

- `lifecycle` makes every status change: register (pending), resubmit (rejected to pending), the Admin decision (verified or rejected), deactivate (owner, Admin or role removal), reactivate (Admin), and the Company role grant and removal (`lifecycle::roles`, for the roles crate to call in its own transaction).
- Each step runs in the caller's transaction and writes its `system_action_log` row (`COMPANY_VERIFY`, `COMPANY_DEACTIVATED`, `COMPANY_REACTIVATED`) and its notifications through one outbox.
- Verification links the company's organisation, found only through `company.org_id` and created when missing (W4-COM-3, W4-COM-26). It also adds the owner's verified membership and a verified, active Company role link (W4-COM-20), and drops the owner's cached roles after the commit.
- Approve clears `rejection_reason` (owner ruling Q6). A rejection needs a reason. Verifying needs a verification document. A deactivated company is refused (W4-COM-30). A role grant refuses a rejected or a deactivated company.
- Deactivation sets `deactivated` with `deleted_at`/`deleted_by`. It revokes the accepted co-admin links, cancels the pending invitations, revokes the `COMPANY_MENTOR` grants on the organisation, withdraws open and pending collaborations and clears interest-group sponsorships (W4-COM-9). The audit remark names the path. The owner path tells the co-admins and the Admins; the Admin and role-removal paths tell the owner and the co-admins.

### Registration and profile

- `register/` POST registers one pending company per account. The user row is locked, so two requests at once register one. Name and slug must be free. The Admins are told ("Company Registration Pending").
- `register/` PATCH edits a registration that is not yet verified. A rejected one goes back to review. A rename changes the slug and the organisation title only while the company was never public (pending or rejected).
- `profile/` PATCH is the owner's. The slug stays on a rename and the organisation is renamed (owner ruling Q7). A change of `name`, `legal_name`, `registration_number` or `tax_id` writes a `COMPANY_UPDATE` audit row and tells the Admins ("Company Details Changed", `"{name}" changed its {fields}.`).
- Bodies are strict: an unknown key answers `{"key": ["Unknown field."]}`. Profile fields have byte caps (W4-COM-12) and the link rule (W4-COM-28).
- A slug is Django's `slugify` with `-{n}` on a clash, or `company` when the name has no ASCII letter or digit (W4-COM-31).

### Public pages (owner ruling Q9)

- `profile/public/{slug}/` shows a verified company only: the public fields, the collaboration summary, and the impact summary when the impact report is published (`null` otherwise). Anything else is "Company not found." (body code 404).
- `profile/public/{slug}/jobs/` lists the company's listed jobs (`platform::jobs::LISTED`: active, not expired), newest first then by id. `search` and `sortBy` work as in Django. `rejection_reason` and `eligibility` are `null`.

### Co-admins

- The owner invites by `muid`, up to 5 accepted or pending links, counted under a lock on the company row (W4-COM-13). Inviting oneself or an unknown user is refused. Inviting again reuses a declined or revoked link. The invitee is told.
- `respond/` takes `accept` as a JSON boolean only (default true, W4-COM-11). Leaving tells the owner. The owner revokes an accepted link (the co-admin is told) or cancels an invitation.

### Jobs (owner ruling Q1)

| Action | Owner, co-admin | Active mentor | Inactive mentor |
|---|---|---|---|
| list, detail, analytics | every job | active jobs and their own | nothing |
| create | a draft | a posting waiting for approval (at most 5 waiting or returned, under the company lock); the owner is told | nothing |
| edit | any job but a rejected one | their own draft, waiting or returned job; `Active` becomes `Pending Approval` | nothing |
| delete, close, pending list, approve, reject, request changes | yes | no (403) | nothing |

- `job_type`, `duration_unit`, `certificate_provided` and `status` are checked against their choices, ignoring case, and stored in their canonical form (W4-COM-6). `duration_value` and `duration_unit` come as a pair. `hourly_rate` has at most 2 decimal places. A `min_karma` rule value must be an integer (W4-COM-7). An edit that sends `rules` replaces them.
- Lists are ordered newest first, then by id (W4-COM-22). A request-changes note or reject reason is at most 500 characters (W4-COM-19). Approving, rejecting and requesting changes tell the author.
- `view/` counts one view per job and client address per hour. The dedupe key is Django's `job_view_dedup:{job}:{ip}` in the Django cache, keyed on `platform::client_ip` (W4-COM-27). A job that is not listed answers "Job not found or access denied." (body code 404) with `error_code: JOB_NOT_FOUND`.
- Analytics give `total_views`, `total_applications`, `total_hired` and `conversion_rate_percentage` (2 decimals). An unknown job answers as `view/` does.

### Applications

- Applying needs an account that is not suspended and a listed job (W4-COM-8). Then, in Django's order: the fields (`resume_link` required, a valid URL), an earlier application, the company's own people (owner, co-admins, mentors), and the first unmet rule ("Insufficient Karma. Minimum {n} required."). Two applications at once leave one; the other answers "already applied" (W4-COM-13).
- The company's applicant list is newest first, then by id, or by `sortBy`. A deleted job answers 404. Status decisions take the choices ignoring case. `Rejected` needs a reason. A `Selected` application is locked. The applicant is told.
- `applications/me/` hides applications to deleted jobs. Each job is shown as the job board shows it. Withdraw and resubmit follow Django's status rules; resubmitting needs a listed job.

## Roles

- `company.admin` (granted to Admins) guards `summary/`, `list/`, `{company_id}/`, `verify/`, and the Admin deactivate and reactivate. It is checked before the body is read; anyone else gets 403 "You do not have the required role to access this page.".
- The staff routes use the actor rules above. They read verified company, link and grant rows, not the token's roles claim.
- Admins notified by the lifecycle are the holders of a verified, active Admins link (`Audience::Admins`, W4-COM-21).

## Data

- Reads and writes `company`, `company_admin_link`, `company_jobs`, `company_job_rules`, `user_job_application`, `organization`, `user_organization_link`, `user_role_link`, `mentor_scope_grant`, `company_collaboration` and `interest_group` (sponsor).
- Reads `user`, `user_mentor`, `mentor_application`, `role`, `skill`, `country`, `state`, `zone`, `district`, `company_feedback`, `karma_activity_log`, `task_list`, `events`, `events_connection`, `mentorship_session` and `mentorship_session_user_link`.
- Writes `notification` and `system_action_log`.
- Uses the Django cache (Redis) for the view dedupe.

## Caching and freshness

- Public profile answers are kept 60 s per slug, and public job lists 60 s per slug and query, misses included. A change shows within a minute.
- Each public route allows 60 requests a minute per client address (`platform::client_ip`). More answer 429.
- If the Django cache is down, a view is not counted (W4-COM-32).

## Differences from Django

| Bug | Change |
|---|---|
| W4-COM-2 | The company a caller acts for is chosen in a fixed order, and `company_id` picks one from the caller's set (owner ruling Q3) |
| W4-COM-3 | Every verification links the company's organisation |
| W4-COM-4 | Approval clears the request-changes note; public and applicant job lists always show `rejection_reason: null` (owner ruling Q6) |
| W4-COM-5 | The Admin detail adds `verification_document_url`, `legal_name`, `registration_number` and `tax_id` |
| W4-COM-6 | Choice fields and application statuses are checked ignoring case and stored in canonical form; bad values answer 400, not 500 |
| W4-COM-7 | Rule values are integers, checked on write |
| W4-COM-8 | Apply, view and resubmit all need a listed job; applicants of a deleted job answer 404 |
| W4-COM-9 | Deactivation also cancels invitations, revokes mentor grants and withdraws collaborations (owner ruling Q4) |
| W4-COM-10 | Every path, the role grant and removal included, goes through one lifecycle that audits and notifies; a grant refuses rejected and deactivated companies |
| W4-COM-11 | `accept` must be a JSON boolean |
| W4-COM-12 | Profile fields have byte caps |
| W4-COM-13 | Duplicate registrations and applications at once answer 400; the co-admin and mentor caps are counted under a lock |
| W4-COM-14 | Impact figures count approved karma only |
| W4-COM-15 | The summary's `total_jobs` counts jobs that are not deleted |
| W4-COM-18 | The slug stays on a profile rename; changes of the legal fields write an audit row and tell the Admins (owner ruling Q7) |
| W4-COM-19 | Notes and reasons over 500 characters answer 400, not 500 |
| W4-COM-20 | The owner's Company role link is set verified and active |
| W4-COM-21 | Only verified, active Admins are notified |
| W4-COM-22 | Job and application lists end their order with `id` |
| W4-COM-24 | Fixed (details in the confidential notes) |
| W4-COM-25 | Fixed (details in the confidential notes) |
| W4-COM-26 | Fixed (details in the confidential notes) |
| W4-COM-27 | Fixed (details in the confidential notes) |
| W4-COM-28 | Fixed (details in the confidential notes) |
| W4-COM-29 | Fixed (details in the confidential notes) |
| W4-COM-30 | Verifying or rejecting a deactivated company is refused; an Admin reactivates it instead |
| W4-COM-31 | A name with no ASCII letter or digit gets the slug `company` (Django made an empty slug) |
| W4-COM-32 | When the Django cache is down the view is not counted, instead of a 500 |

Other differences, kept on purpose:
- Registration writes no audit row, as in Django.
- A role grant verifies without a document check (the grant itself is the review); its audit row says so in `remarks`.
- A stranger gets 404 on job routes, not 403.
- Mentors get a new 403, "Only the company owner or a co-admin can do this.", on the owner's and co-admins' actions (owner ruling Q1).

## Tests

- `crates/companies` unit tests (some with proptest) and doctests: slugify and free slugs, the form checks and caps, the choice, decimal and duration checks, rule values, the Q1 standings and mentor edits, the actor ranks, the lifecycle remarks and audit rows, the list filters, the response shapes and the rating maths.
- `crates/server/tests/api/companies/`:
  - `register.rs`: one registration per account, the lock, Admin notes, the status detail, editing and resubmitting, slugs;
  - `admin.rs`: the 403s, the summary, list filters and sorts, the review fields, verify and reject with the org, role link, audits and notes;
  - `deactivation.rs`: owner and Admin deactivation with every cascade, reactivation;
  - `roles.rs`: the role grant and removal outcomes;
  - `profile.rs`: who acts for which company, the owner's edits, the watched fields;
  - `public.rs`: the public page and job list, the 60 s caches and the limiter;
  - `delegates.rs`: invitations, answers, leaving, revoking, the cap under concurrency;
  - `jobs.rs`, `jobs_review.rs`: posting, reading, editing, deleting and reviewing by role, the mentor cap;
  - `views.rs`: the view counter with Django's key, the cache down, analytics;
  - `apply.rs`, `applications.rs`: applying on both mounts, the refusals, two applications at once, the company's decisions, the applicant's side.
- `crates/server/tests/api/site_jobs.rs` pins `jobs/all/` as the alias of `public/jobs/`.
- Every test makes its own accounts and rows (marked `w4c…`) and removes them.
