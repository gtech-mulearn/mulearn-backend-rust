# Events (`crates/events`)

The events module holds the one rule that decides which events a viewer may see ([ADR 0030](../../adr/0030-one-event-visibility-rule.md)), the three public event reads and, since wave 4, the dashboard events module (`api/v1/dashboard/events/`, Django `api/dashboard/events/`). The calendars use the same rule. The event tasks and the task feed are served by the `tasks` crate (`crates/tasks/src/event/`), which reads this crate's manager check and visibility rule.

## Routes

| Method | Path | Access | Django view |
|---|---|---|---|
| GET | `public/events/` | public; a login widens what is shown | `public_views.py::PublicEventListAPI` |
| GET | `public/events/featured/` | same | `PublicEventFeaturedAPI` |
| GET | `public/events/{id}/` | same | `PublicEventDetailAPI` |

A bad or expired token is treated as no login.

### Dashboard routes (`dashboard/events/…`)

| Method | Path | Access | Module |
|---|---|---|---|
| GET | `meta/categories/`, `meta/event-type-scope/`, `meta/linkable-events/` | public (a login widens linkable events) | `dash/meta.rs` |
| GET | `meta/organizer-options/` | login; `can_create_as_admin` is `event.organise_as_mulearn` | `dash/organizer.rs` |
| GET | `meta/collaboration-targets/` | login | `dash/invitable.rs` |
| GET | `` (list), `featured/`, `is-featured/` | login | `dash/browse.rs` |
| GET | `calendar/` | public; a login widens it | `dash/calendar.rs` |
| GET | `{id}/` | login | `dash/view.rs` |
| POST, DELETE | `{id}/interest/` | login | `dash/view.rs` |
| GET | `ig/{id}/`, `ig/cluster/{cluster}/`, `campus/{id}/`, `campus-ig/{id}/`, `company/{id}/` | login | `dash/scoped.rs` |
| GET, POST | `manage/` | login; create needs `event.create`, a `CampusIGLead` title or the Mentor role; `event.organise_any` skips the company and campus checks | `dash/manage/list.rs`, `create.rs` |
| GET, PUT, PATCH, DELETE | `manage/{id}/` | the event's managers; `event.view_any` reads, `event.manage_any` writes (DELETE cancels) | `dash/manage/edit.rs` |
| POST | `manage/{id}/publish/` | managers, `event.manage_any` | `dash/manage/publish.rs` |
| GET | `manage/{id}/analytics/` | managers, `event.view_any` | `dash/analytics.rs` |
| GET, POST | `manage/{id}/co-owners/` | managers; `event.view_any` lists, `event.manage_any` adds | `dash/owners.rs` |
| DELETE | `manage/{id}/co-owners/{co_owner_id}/` | managers, `event.manage_any` | `dash/owners.rs` |
| GET, POST | `manage/{id}/collaborators/` | managers; `event.view_any` lists, `event.manage_any` invites | `dash/collab/mod.rs` |
| DELETE | `manage/{id}/collaborators/{cid}/` | managers, `event.manage_any` | `dash/collab/mod.rs` |
| POST | `manage/{id}/collaborators/{cid}/accept/`, `…/reject/` | the invite's responders | `dash/collab/answer.rs` |
| GET | `my-invites/` | login | `dash/invites.rs` |
| GET | `admin/` | `event.review` | `dash/review/admin.rs` |
| POST | `admin/{id}/approve/`, `admin/{id}/reject/` | `event.review` | `dash/review/admin.rs` |
| PATCH | `admin/{id}/feature/` | `event.review` | `dash/review/admin.rs` |
| POST | `mentor/{id}/approve/`, `…/reject/` | Mentor in scope | `dash/review/tiers.rs` |
| POST | `campus/{id}/approve/`, `…/reject/` | campus titles linked to the event's campus, or `event.review` | `dash/review/tiers.rs` |
| POST | `company/{id}/approve/`, `…/reject/` | the company's owners, or `event.review` | `dash/review/tiers.rs` |
| GET, POST | `manage/{id}/tasks/` | managers; `event.view_any` lists, `event.manage_any` creates | `tasks::event` |
| GET | `manage/{id}/tasks/meta/` | managers, `event.view_any` | `tasks::event` |
| GET, PATCH, DELETE | `manage/{id}/tasks/{task_id}/` | managers; `event.view_any` reads, `event.manage_any` writes | `tasks::event` |
| GET | `tasks/` | login | `tasks::event::feed` |

Every route of the area is ported; none is left 405. A manager is the creator, a co-owner, or the owner, co-admin or company mentor of the organising company (the `event.managers` resource rule); `event.view_any` and `event.manage_any` (Admins) reach every event, reads and writes. `event.review` (Admins) decides any review stage, features events, and publishes or edits without a review. `event.organise_as_mulearn` (Admins, Enabler, Lead Enabler) creates events as μLearn; `event.organise_any` (Admins) organises for any company or campus. Refusals keep Django's texts and status codes: 400 "Event not found." for a missing or hidden event, 400 for the manager and tier checks, 403 for a non-Admin organising as an organiser they do not hold; approving one's own event (every tier, Admins included) answers as Django's company tier does, HTTP 400 with `statusCode` 403.

### Writes, logs and notices

- Every write runs in one transaction with the event row locked and writes an `events_log` row in Django's JSON shape (`{action, changes, details}`).
- A review decision writes Django's `system_action_log` row, every column as Django sets it (actor, the creator as subject, `events`, `{status}` before and after, the reject reason as remarks): `IG_EVENT_APPROVE` / `IG_EVENT_REJECT` at the mentor tier, `CAMPUS_EVENT_*` at the campus tier, `COMPANY_EVENT_*` at the company tier (an Admin deciding there included), none at the admin tier. A cancel writes none, as Django's does.
- Creates, edits, publishing, featuring, co-owners and collaborators also write an `EVENT_CREATE` or `EVENT_UPDATE` row, which Django does not (BLUEPRINT A1-1).
- Notifications go through `notify::dispatch` after the commit, with Django's types and texts: approval stages, rejections, publishing, the pending queues, co-owners added or removed, collaborators invited, accepted, rejected or removed. The actor is never told. A campus event waiting for its campus goes to the campus's reviewers by held role links only (verified, active, not taken back, not expired: ACC-6).
- Collaborator responders (B-Q7): one rule gives both the people told of an invite and the people who may answer it. An IG invite is answered by the holders of its `{code} IGLead` title; a campus (College or School) by its Campus Leads and Lead Enablers with a verified, non-alumni link; a company by its owner and accepted co-admins; a campus IG by the holders of `{code} CampusIGLead` linked to the event's campus. Admins answer only what the rule gives them. `my-invites/` lists the pending invites the same rule lets the caller answer.
- Event tasks (B-Q5) are created pending and inactive; an edit of the karma, type or IG of an approved task sends it back to pending; delete is soft and refused while karma logs name the task.
- Covers and banners (B-Q6) are an upload, a stored key of their folder, this server's URL of one, or an outside URL that is downloaded through the media module; a replaced file of the image's own folder is deleted.

## Visibility (`visibility.rs`)

An event is listed when it is **active** (not deleted, `published` or `ongoing`, and its end is not yet past) and the viewer may see its scope:

| Scope | Anonymous | Logged in |
|---|---|---|
| `global` | shown | shown |
| `campus` | hidden | the viewer has a verified link to the event's organisation |
| `ig` | hidden | the viewer is a member of the event's IG |
| `campus_ig` | hidden | both of the above |
| `company` | hidden | the viewer has a verified link to the event's organisation |

`Viewer::of` reads a logged-in viewer's verified organisations and IGs in one query, as Django does, and `visibility::condition` adds the rule to a query's `WHERE` clause as `IN` lists of those ids. A scope whose list is empty is left out. The first port used correlated `EXISTS` subqueries per event row instead; that made the logged-in events list slower than Django's (86 against 154 requests a second on the bench copy), and the `IN` lists brought it level. The integration tests compare its results with an independently written query of the same rule, for an anonymous viewer and a campus member.

## The lists

`public/events/` and `public/events/featured/` answer `{data: [...], pagination}` in `response`, ordered by start time, newest first, then id. The featured route lists featured events only, whatever `is_featured` says.

| Parameter | Effect |
|---|---|
| `status` (repeatable, comma-separated, any case) | `upcoming`: not started; `ongoing`: started and not ended; both: either. Other words are ignored |
| `start_date`, `end_date` (`YYYY-MM-DD`) | starts on or after, ends on or before that UTC day; other values are ignored |
| `event_type`, `scope`, `ig_id`, `campus_id` | the event's type, scope, scope IG, scope organisation |
| `cluster` | the organising IG's category |
| `is_featured` | `true` in any case for featured, anything else for not featured |
| `tags` | the tag list contains the text, case-insensitive |
| `search` | title, description or venue city contains the text (case- and accent-insensitive) |
| `pageIndex`, `perPage` | paging as everywhere ([pagination](../platform/pagination-and-search.md)) |
| `sortBy` | `start_datetime`, `-start_datetime`, `created_at`, `-created_at`, `interest_count` (always most first); ties by id |

Each item has Django's keys in Django's order: `id, title, slug, cover_image, status, scope, event_scope, event_type, start_datetime, end_datetime, venue, organizer, is_featured, is_collaboration, interest_count, min_karma, tags, user_limit, category_id, category_name, viewer_interest_status`.

- `venue.venue_online_link` is shown only for a global event without a karma gate (`min_karma` null or 0), whoever asks.
- `organizer.organiser_ig` is the short IG object with its images when the organiser type is `global_ig` or `campus_ig`; `organiser_campus` and `organiser_company` are `{id, title, org_type}` for those types.
- `cover_image` is a full URL ([media](../platform/media.md)).
- `viewer_interest_status` is always `null` on these routes.

## The detail

`public/events/{id}/` answers the list fields plus `description`, `banner_image`, `scope_org`, `scope_ig`, `scope_ci_id`, `registration_url`, `registration_deadline`, `linked_tasks`, `collaborators`, `viewer_can_access_registration`, `viewer_access_blocked_reason`, `created_at` and `updated_at`, in Django's order. Creator, editor and co-owners are never shown.

- An event that does not exist, is not active, or that the viewer may not see is 400 `Event not found.`
- `viewer_can_access_registration` is true only for a global event without a karma gate; when false, `registration_url` and the online link are `null`.
- `linked_tasks`: the event's tasks that are not deleted, by id, each `{id, title, description, hashtag, karma, bonus_time, bonus_karma, active, ig}`.
- `collaborators`: accepted IG, campus, campus-IG and company collaborators, by when they were added, each with `entity_detail` (the short IG or organisation object, or `{campus_ig_id}`).

## Roles

No role is checked. The viewer's organisation links and IG memberships decide which scoped events are shown.

## Data

The public reads read `events`, `categories`, `interest_group`, `organization`, `user_organization_link`, `user_ig_link`, `events_connection`, `task_list`, `media_attachment` and `media_asset`, and write nothing. The dashboard routes also read role links, mentor grants, company owners and wallets, and write `events`, `events_connection`, `events_interest`, `events_log`, `task_list`, `notification`, `broadcast_notification` and `system_action_log`.

## Caching and freshness

None: every request reads the database. A list page is 3 queries (count, page, IG images); the detail is 5 or 6.

## Changes from Django

| Bug | Change |
|---|---|
| W1-B26 | The sort map's dead `-start_datetime` key is dropped; it sorted the same as `sortBy=-start_datetime` does now |
| W1-B33 | Logged-in viewers also see their own scoped events (ADR 0030); Django showed global events only |
| W1-B38 | Linked tasks leave out deleted tasks; linked tasks and collaborators have an order |
| W1-B39 | A well-formed but impossible date (`2026-02-30`) is ignored; Django answered 500 |
| W4-EVT-1 | Bad `start_date`/`end_date` on the dashboard lists are ignored, as on the public lists; Django answered 500 |
| W4-EVT-2 | Lists load their people, groups, images and links in a few queries per page, not per row |
| W4-EVT-3 | `is_featured` is read as a strict boolean (else 400); the log keeps the old value; an unchanged flag logs nothing |
| W4-EVT-4 | Create writes an `EVENT_CREATED` history row; history summaries match the actions casefolded |
| W4-EVT-5 | Admins also see the drafts they manage in `manage/` |
| W4-EVT-6 | The approver of an event's current stage can open it |
| W4-EVT-7 | The mentor tier refuses organiser types outside it on reject too, with the approve text |
| W4-EVT-8 | A collaborator invite must name an existing group, College or School, or Company organisation (a campus IG only on an event with a campus); `role_label` (100) and `reason` (500) longer than their columns are 400, not 500 |
| W4-EVT-9 | Removing interest never drives the counter below 0; ended events take no new interest |
| W4-EVT-10 | `tasks/` leaves out deleted tasks, and `completed` marks the tasks the caller earned approved karma for; analytics keep Django's keys and zeros |
| W4-EVT-11 | Role titles are compared casefolded; the campus context comes from verified links |
| W4-EVT-12 | Pickers are ordered; `my-invites/` follows the responder rule for Admins too, leaves out cancelled events and stops at 500; the calendar allows 93 days, as its text says |
| W4-EVT-13 | A slug taken by a concurrent create is retried |
| W4-EVT-14 | One responder rule for the people told of an invite and the people who may answer it |
| W4-EVT-15 | Only active IG memberships count for visibility (B-Q9); this also changes the public reads (parity: INTENDED) |
| W4-EVT-16 | |
| W4-EVT-17 | |
| W4-EVT-18 | |
| W4-EVT-19 | |
| W4-EVT-20 | |
| W4-EVT-21 | |
| W4-EVT-22 | |
| W4-EVT-23 | |
| W4-EVT-24 | |
| W4-EVT-25 | |
| W4-EVT-26 | A negative `min_karma` is 400; the column is unsigned, so Django answered 500 |
| W4-EVT-27 | The calendar orders events with the same start and end by id; Django left their order to the database |

## Tests

- `crates/events/src/visibility.rs`, `filters.rs`: the rule's property tests; every filter, placeholder counts, date parsing.
- `crates/server/tests/api/events_public.rs`: lists against SQL for anonymous and member viewers, paging, every filter, sorting, item and detail keys, joining-link rules, collaborators, linked tasks, not-found cases.
- `crates/server/tests/api/events/`: every dashboard route: access per caller (anonymous, plain user, manager, co-owner, each review tier, Admin), visibility of campus events on every read, create/edit/publish/cancel with their history and audit rows, featuring, each review tier's decisions with Django's audit row (none at the admin tier), self-approval at the admin, campus and company tiers, collaborator responders and their notices, co-owners, covers, interest, event tasks (re-review, soft delete refused while karma logs exist) and the task feed, with exact bodies.
- The test database copies dev, whose `events` table keeps a legacy `name` column (not in db-scripts `latest.sql`, not in Django's model) that is NOT NULL with no default; the suite gives it the default `''` a non-strict server gives it, so creates succeed under the local server's strict mode.
