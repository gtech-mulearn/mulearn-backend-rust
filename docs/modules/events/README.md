# Events (`crates/events`)

The events module holds the one rule that decides which events a viewer may see ([ADR 0030](../../adr/0030-one-event-visibility-rule.md)) and the three public event reads. The calendars use the same rule. Wave 4 adds the event management routes here.

## Routes

| Method | Path | Access | Django view |
|---|---|---|---|
| GET | `public/events/` | public; a login widens what is shown | `public_views.py::PublicEventListAPI` |
| GET | `public/events/featured/` | same | `PublicEventFeaturedAPI` |
| GET | `public/events/{id}/` | same | `PublicEventDetailAPI` |

A bad or expired token is treated as no login.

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

Reads `events`, `categories`, `interest_group`, `organization`, `user_organization_link`, `user_ig_link`, `events_connection`, `task_list`, `media_attachment` and `media_asset`. Writes nothing.

## Caching and freshness

None: every request reads the database. A list page is 3 queries (count, page, IG images); the detail is 5 or 6.

## Changes from Django

| Bug | Change |
|---|---|
| W1-B26 | The sort map's dead `-start_datetime` key is dropped; it sorted the same as `sortBy=-start_datetime` does now |
| W1-B33 | Logged-in viewers also see their own scoped events (ADR 0030); Django showed global events only |
| W1-B38 | Linked tasks leave out deleted tasks; linked tasks and collaborators have an order |
| W1-B39 | A well-formed but impossible date (`2026-02-30`) is ignored; Django answered 500 |

## Tests

- `crates/events/src/visibility.rs`, `filters.rs`: the rule's property tests; every filter, placeholder counts, date parsing.
- `crates/server/tests/api/events_public.rs`: lists against SQL for anonymous and member viewers, paging, every filter, sorting, item and detail keys, joining-link rules, collaborators, linked tasks, not-found cases.
