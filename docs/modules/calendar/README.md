# Calendar (`crates/calendar`)

The calendar module serves the seven public calendars and the dashboard calendar. Every calendar uses the same session bucket rule ([ADR 0029](../../adr/0029-public-session-calendars-follow-the-dashboard.md)) and the events module's visibility rule ([ADR 0030](../../adr/0030-one-event-visibility-rule.md)).

## Routes

| Method | Path | Access | Django view |
|---|---|---|---|
| GET | `calendar/ig-mentor/{id}/sessions/` | public; a login can show meeting links | `calendar_view.py::IGMentorSessionCalendar` |
| GET | `calendar/campus-mentor/{id}/sessions/` | same | `CampusMentorSessionCalendar` |
| GET | `calendar/company/{id}/sessions/` | same | `CompanySessionCalendar` |
| GET | `calendar/events/` | public; a login widens what is shown | `EventCalendar` |
| GET | `calendar/ig/{id}/events/` | same | `IGEventCalendar` |
| GET | `calendar/campus/{id}/events/` | same | `CampusEventCalendar` |
| GET | `calendar/company/{id}/events/` | same | `CompanyEventCalendar` |
| GET | `dashboard/calendar/events/` | public; a token that is sent and refused is 403/1000 | `dashboard_calendar_view.py::DashboardCalendarAPI` |

On the seven public calendars a bad or expired token is treated as no login. They share one limit of 60 calls a minute per client, keyed on the address the trusted proxy recorded (DRF's throttle text, `Retry-After`). The dashboard calendar has no limit.

Only the dashboard calendar has callers in the workspace: the dashboard and the app.

## Buckets (`buckets.rs`)

Every answer groups its items as `{upcoming, ongoing, completed}`.

| Item | upcoming | ongoing | completed | not shown |
|---|---|---|---|---|
| session | `SCHEDULED`, starting later | `SCHEDULED`, already started | `COMPLETED`, `CANCELLED`, `REJECTED` | `REQUESTED`, `PENDING_APPROVAL` |
| event | `published` | `ongoing` | `completed` | every other status, and deleted events |

Nothing marks sessions completed automatically, so a `SCHEDULED` session that is never closed stays under "ongoing", as on the dashboard. `buckets::session` is the only place the rule is written; property tests check that a shown session lands in exactly one bucket for any clock, and that a scheduled session only moves from upcoming to ongoing.

## Session calendars (`sessions.rs`)

1. The id is trimmed. The IG, College or Company is looked up; when it does not exist the answer is 400 `Interest Group not found`, `Campus not found` or `Company org not found`.
2. The sessions of that IG, campus or company are read: not deleted, in a shown status, ordered by start, then id. Their participants come from one second query that runs at the same time.
3. The sessions go into their buckets at the time of the request.

| Parameter | Effect |
|---|---|
| `month` | `YYYY-MM` or `YYYY-M` (month 1 to 12): sessions starting in that UTC month. Empty: no month. Anything else: 400 `Invalid month provided.`, after the lookup in step 1 |
| `status` | one status, any case (upper-cased, as in Django). A hidden status or an unknown word gives three empty lists |

Each item has Django's keys in Django's order: `id, title, description, mode, starts_at, ends_at, status, meeting_link, venue, mentor_name, mentee_count`.
- `mentor_name`: the full name on the `MENTOR` participant link with the lowest link id, else the session creator's.
- `mentee_count`: the number of `MENTEE` links (co-mentors are not counted).
- `starts_at`, `ends_at`: DRF datetimes (`2026-12-18T11:30:00Z`).
- `meeting_link`: shown only to holders of `mentor.view_session_links` (verified Admins), the session's creator, the user who requested it, and its participants (ids compared trimmed and without case). Everyone else gets `null`.

## Event calendars (`events.rs`)

1. On the IG, campus and company calendars, the id is trimmed and looked up as for sessions (400 `Interest Group not found`, `Campus not found`, `Company not found`). Their events are those scoped to or organised by that IG or organisation.
2. Events are listed when they are not deleted, are `published`, `ongoing` or `completed`, and the viewer may see them (`events::visibility`). They are ordered by start, then id.

| Parameter | Effect |
|---|---|
| `month` | as for sessions, on the event's start |
| `status` | `upcoming`, `ongoing` or `completed` (any case) keeps that bucket; any other value keeps all three |
| `scope` (`calendar/events/` only) | the event's scope, lower-cased |

Each item: `id, title, slug, status, start, end, venue_type, organiser_name, category_name, is_featured`. `organiser_name` is the organiser organisation's title for `campus` and `company` organisers, the organiser IG's name for `global_ig` and `campus_ig`, and `muLearn` otherwise or when that row is missing.

## Dashboard calendar (`dashboard.rs`)

1. A token that is sent and refused is 403 with `statusCode: 1000`, before anything else ([ADR 0031](../../adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md)).
2. The window, in UTC, with Django's 400 messages:
   - `month`: a month name or its three-letter form, any case, surrounding spaces ignored (`Invalid month provided.`). `year` is the current UTC year when it is missing or not all digits (`Invalid year provided.` outside 1 to 9999).
   - Otherwise `start_date` and `end_date` (`YYYY-MM-DD`). Both days are included, and the range is at most 93 days (`Invalid date format. Use YYYY-MM-DD.`, `start_date must be before or equal to end_date.`, `Date range must not exceed 93 days.`).
   - Otherwise: `Please provide either (month) OR (start_date and end_date).`
3. Events the viewer may see that overlap the window (start before its end, end after its start), at most 100 per bucket.
4. Sessions, for a mentor only: a verified, active `Mentor` role, or an active scope grant on an `APPROVED` mentor application whose user has an active mentor profile. These are the sessions the viewer leads as `MENTOR` that overlap the window, at most 100 per bucket, with every meeting link shown. Everyone else gets three empty lists. Events and sessions are read at the same time.

`status` (`upcoming`, `ongoing`, `completed`, any case) keeps one bucket of both events and sessions; any other value empties both. The answer is `{events: {upcoming, ongoing, completed}, sessions: {upcoming, ongoing, completed}}`; the item shapes are those of the public calendars.

## Roles

- Meeting links: holders of `mentor.view_session_links` (verified `Admins`) see every link on the public session calendars ([permission matrix](../../roles/permission-matrix.md)).
- Dashboard sessions: the verified `Mentor` role or an active mentor scope grant. This decides what the answer shows, not whether the route can be called.
- Events: no role. The viewer's verified organisation links and IG memberships decide which scoped events are shown.

Roles are read from the database (`platform::permission`), never from the token, as Django does.

## Data

Reads `mentorship_session`, `mentorship_session_user_link`, `user`, `interest_group`, `organization`, `events`, `categories`, `user_organization_link`, `user_ig_link`, `user_role_link`, `role`, `mentor_scope_grant`, `mentor_application` and `user_mentor`. Writes nothing.

## Caching and freshness

- Session calendars: the session list of each calendar, month and status is kept for 60 s and built once when many requests arrive together. Buckets and meeting links are decided per request, so a cached list never shows a link to the wrong caller. The Admin check runs only when a listed session has a link.
- Event calendars: the anonymous answer of each calendar, month, scope and status is kept for 60 s as bytes. Logged-in viewers get a fresh answer.
- Both caches hold at most 64 MiB each, with entries weighed by size: the database folds accents, so spellings like `scope=glóbal` each cache a full answer under their own key.
- Dashboard calendar: not cached.

## Changes from Django

| Bug | Change |
|---|---|
| W1-B8 | Session calendars show only scheduled, completed, cancelled and rejected sessions, in the dashboard calendar's buckets (ADR 0029). Django showed requests and pending sessions, and put every past session that was not completed, a cancelled one included, under "ongoing" |
| W1-B9 | A malformed `month` is 400 `Invalid month provided.`; Django ignored it and sent the whole history. Lists break ties on the id. Public answers are cached for 60 s, and the public calendars allow 60 calls a minute per client (ADR 0025). Without `month` the whole history is still sent |
| W1-B10 | The id is trimmed once and the trimmed id is used for the session filter too; Django found the calendar with the trimmed id and then filtered with the untrimmed one |
| W1-B11 | A refused token on the dashboard calendar is 403/1000, like every route; Django answered 401 (ADR 0031) |
| W1-B33 | Every event calendar uses the one visibility rule (ADR 0030); details in the confidential wave-1 blueprint |

## Tests

- `crates/calendar/src/buckets.rs`, `window.rs`: property tests of the bucket rule and month parsing; Django's dashboard window messages and edge cases (December 9999, the 93-day limit).
- `crates/calendar/src/sessions_tests.rs`: who may see a meeting link (creator, requester, every participant; never a match on an empty id), the mentor name rule, the cache weight.
- `crates/server/tests/api/calendar_sessions.rs`: buckets against SQL for every session calendar, hidden statuses, item keys, mentor name and mentee count, meeting links for anonymous callers, a mentee, a creator and an Admin (an unverified or inactive Admins link counts as none; cached rows never leak a link), month and status filters, trimmed and upper-case ids, unknown ids, the shared limit.
- `crates/server/tests/api/calendar_events.rs`: anonymous and member answers against SQL, item keys and organiser names, filters, the cached bytes, IG, campus and company calendars, unknown ids.
- `crates/server/tests/api/calendar_dashboard.rs`: every window message, the refused token, anonymous and member events by month and by range against SQL, status filters, the per-bucket cap for events and sessions, mentors by role and by grant, and session leaders who are not mentors (no role, an unverified role, an application not approved). The mentor check is also run on inserted rows: an inactive profile, an inactive grant and a pending application each fail, all active passes.
