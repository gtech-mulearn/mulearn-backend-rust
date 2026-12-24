# Notification feed (`feed/`)

The feed shows a user their own notifications (`notification`, "personal") and the announcements that reach them (`broadcast_notification`, "broadcast") as one list. The dashboard and the app call every route below.

## Routes

| Method | Path | Access | Django view |
|---|---|---|---|
| GET | `notification/` | login | `notification_view.py::NotificationListView` |
| GET | `notification/unread-count/` | login | `UnreadCountView` |
| PATCH | `notification/read-all/` | login | `MarkAllReadView` |
| PATCH | `notification/read/` | login | `MarkReadBulkView` |
| DELETE | `notification/delete/all/` | login | `DeleteAllView` |
| PATCH | `notification/{id}/read/` | login | `MarkReadView` |
| PATCH | `notification/{id}/archive/` | login | `ArchiveView` |
| DELETE | `notification/{id}/` | login | `DeleteOneView` |

A missing or bad token is 403 with `statusCode: 1000`. Other methods are 405.

## Audience

A user sees a broadcast when it has not expired (`expires_at > now`) and its target reaches them:

| `target_type` | Reaches the user when |
|---|---|
| `global` | always |
| `campus` | they have a verified link to that organisation |
| `interest_group` | they have an active LEARNER link to that IG. Mentors and leads do not see it (W2-NTF-6, kept as in the Django feed) |
| `campus_ig` | the chapter's organisation is one of their verified ones and its IG one of their LEARNER IGs |
| `event_interest` | they marked interest in that event |
| `event_coowners` | they co-own that event, or created it |

The rule is written once (`audience.rs`). Each membership is an indexed subquery, so the cost does not grow with the audience.

## The list (`list.rs`)

Personal rows are shown when not archived and not expired (`expires_at` empty or later than now). Broadcasts are shown when they reach the user and have no archive receipt. Both sides run as one `UNION ALL`. The count and the page run at the same time.

| Parameter | Effect |
|---|---|
| `isRead` or `is_read` (`isRead` wins) | `true` in any case: read rows only. Any other value: unread rows only. A broadcast is read when the user has a receipt with `read_at` |
| `type` (repeatable) | rows of those types. `type=` matches nothing |
| `category` | rows of that category; empty is ignored |
| `fromDate` / `from_date` | created at or after. A date means the start of that day |
| `toDate` / `to_date` | created at or before. A date means the end of that day |
| `sortBy` / `sort_by` | `created_at`: oldest first. Anything else: newest first |
| `page`, `page_size` | 1-based page, 20 rows by default, at most 100. A value under 1 becomes 1. A non-integer in either resets both to page 1 of 20 |

Dates are read as Django reads them ([forms.md](../platform/forms.md#djangos-date-parsers-dateparsers)): an ISO datetime, with or without an offset, or a date. A value Django cannot read is ignored.

Rows are ordered by `created_at`, then source (`personal` before `broadcast` when newest first), then id, all in the sort direction.

Each item has Django's keys in Django's order: `id` (hyphenated), `type`, `category`, `title`, `description`, `entity_type`, `entity_id`, `is_read`, `is_archived`, `created_at` (DRF format), `read_at`, `source` (`personal` or `broadcast`), `redirect_url`. A broadcast's `is_archived` is always `false`, `read_at` comes from the user's receipt, and `redirect_url` is its `url`.

The answer is `{count, page, page_size, results}`.

## The badge (`badge.rs`)

`unread-count/` answers `{"unread_count": n}`, where `n` is the number of unread items the feed shows: unread, unexpired personal rows and unread visible broadcasts. It is cached for 60 seconds in Django's Redis under `:1:notif:unread:<user_id>`, as plain text, the key Django uses. Every mark below that changes something deletes the key. When Redis cannot be reached, the count is read from the database.

## Marks (`receipts.rs`, `sync.rs`)

| Route | Personal row | Broadcast | Answer |
|---|---|---|---|
| `{id}/read/` | `is_read = 1`, `read_at = now` if unread | receipt with `read_at` (kept if already set) | "Notification marked as read" |
| `{id}/archive/` | `is_archived = 1` | receipt with `archived_at` | "Notification archived" |
| `{id}/` (DELETE) | as archive | as archive | "Notification deleted" |
| `read-all/` | every unread row | every visible broadcast | "{n} notification(s) marked as read" |
| `read/` with `{"ids": [...]}` | the listed rows | the listed visible broadcasts | "{n} notification(s) marked as read" |
| `delete/all/` | every row not archived | every visible broadcast | "{n} notification(s) deleted" |

- `{id}` is read as Python's `uuid.UUID` reads it. An id that is not a uuid, is someone else's, is expired or does not reach the user gives 404 with `statusCode: 404` and "Notification not found".
- The personal row is looked up first, by its hex id or its hyphenated id. A broadcast is looked up only when no personal row matches.
- `read/` needs `ids` to be a non-empty list (else 400 "'ids' must be a non-empty list") of at most 100 items (else 400 "'ids' must have at most 100 items"). Ids that are not uuids, not the caller's or not visible are skipped. Any other body (a JSON list, a form) gets the first 400.
- `n` counts rows and receipts that changed. A row already read is not counted again.
- Bulk marks run in one transaction. Receipts are one row per broadcast and user (unique key from alter 1.99): the missing receipts are inserted, then the ones without the mark are updated, so two calls at the same time cannot create two receipts.

## Data

Reads `notification`, `broadcast_notification`, `broadcast_notification_read`, `user_organization_link`, `user_ig_link`, `campus_ig_chapter`, `events_interest`, `events_connection`, `events`. Writes `notification` (`is_read`, `read_at`, `is_archived`) and `broadcast_notification_read`.

## Changes from Django

INTENDED in parity:
- **W2-NTF-1**: an id that is not a uuid gives the route's 404, not 500. A JSON list as the `read/` body gives 400, not 500.
- **W2-NTF-2**: the badge counts what the feed shows. Django counted only personal rows, expired ones included, and never broadcasts.
- **W2-NTF-5**: rows created in the same second keep one order, so pages never repeat or skip a row.
- **W2-NTF-9**: `read/` takes at most 100 ids.
- **W2-NTF-21**: personal rows with a hyphenated id (written before 2023-07-27) can be read, archived and deleted. mu_dev has none today.
- **W2-NTF-28**: a bare `toDate=2026-08-14` covers that whole day, as the Django view intends. On Python 3.10, `parse_datetime` accepts a bare date first and returns midnight, so Django's end-of-day branch never runs.
- **W2-NTF-29**: an impossible date in `fromDate` / `toDate` (`2026-02-30`) is ignored, as an unreadable one is; Django answered 500.
- The badge key is deleted after a broadcast is marked, not only after a personal row.
- Bulk receipts are written under the unique key, so concurrent calls cannot create duplicates.
- **W2-NTF-35**: `read/`, `read-all/` and `delete/all/` hold the caller's row first ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)), so two bulk marks queue instead of racing for the same new receipts. An account suspended or erased meanwhile gets 400 "User not found".

## Tests

- Unit: `ids.rs`, `list.rs` (doc-tests on query parsing and date bounds), `platform::dateparse` (40 cases from Django 4.2 on Python 3.10).
- API (`crates/server/tests/api/notify_feed/`):
  - `list.rs`: the merged feed with exact items, every filter, paging limits, same-second order.
  - `writes.rs`: each mark on both sources, uuid forms, other users' and expired ids, the bulk caps, read-all and delete-all counts, the badge cache (key, text value, TTL, invalidation).
  - `audience.rs`: every `target_type`, reached and not reached, and an IG mentor who is not a learner.

The tests use users with no audience of their own and private draft events, so they do not depend on seed rows. The test that writes a `global` broadcast takes a write lock that the other feed tests take shared.
