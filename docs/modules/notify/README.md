# Notify (`crates/notify`)

The notify module owns notifications: each user's feed, the unread badge, read and archive marks, broadcast administration, push devices, push preferences and campaigns, and the library other crates call to write a notification.

Wave 2 ports it in three parts plus that library. This page lists what is served today.

| Part | Routes | Status | Page |
|---|---|---|---|
| Feed | `notification/`, `unread-count/`, `read-all/`, `read/`, `delete/all/`, `{id}/read/`, `{id}/archive/`, `{id}/` | served | [feed.md](feed.md) |
| Team | `notification/admin/broadcast/`, `broadcast/list/all/`, `broadcast/create/`, `broadcast/update/id/{id}/`, `broadcast/delete/id/{id}/`, `broadcast/delete/all/`, `activity-log/` | served | [team.md](team.md) |
| Push | `push/devices/`, `opened/`, `preferences/`, `admin/config/`, `admin/campaigns/`, `admin/campaigns/{id}/cancel/`, `admin/stats/`, `admin/audience-options/` | served; `admin/test/` and campaign `send` stay on Django until wave 5 | [push.md](push.md) |

## Shared pieces

| File | What it holds |
|---|---|
| `audience.rs` | `VISIBLE`: the one SQL term that says which broadcasts a user sees, and `visible_args` to bind it. The feed, the badge and every mark use it, so they cannot disagree. |
| `ids.rs` | `NotifId`: a notification id read as Python's `uuid.UUID` reads it (hyphens, braces, `urn:uuid:`, any case). It keeps the 32-digit hex form, which Django stores, and the hyphenated form, which rows written before 2023-07-27 may have. |
| `feed/sync.rs` | Writes broadcast receipts (`broadcast_notification_read`): one upsert for one broadcast, and a three-step bulk write for many. |
| `paging.rs` | `page` and `page_size` as the notification views read them (capped at 100), and the row offset of a page. The feed and the team list use it. |
| `links.rs` | The link rule for announcements: an `https://` URL or an app path (W2-NTF-24). |
| `body.rs` | A JSON or form body read as DRF reads it, with shape errors as one general message. The team and push routes use it. |
| `write.rs` | The library producers call (see below). |

## Writing a notification (`write.rs`)

Wave 2's producers (IG lead and mentor grants, IG request decisions, IG task review, impact projects) write Django's two plain kinds:

- **Personal rows** (Django's `NotificationUtils.insert_notification`): `Outbox::personal` writes one note to each distinct recipient. The rows have type `LEGACY` and category `SYSTEM`, and the link goes into both `url` and `redirect_url`. They are never pushed. `Outbox::commit` commits the producer's transaction and then drops each recipient's badge cache (`:1:notif:unread:<id>`), as Django's `on_commit` does.
- **Announcements** (Django's `BroadcastUtils.create_broadcast`): `broadcast` writes one `broadcast_notification` row. `Broadcast::plain` gives Django's defaults: category `SYSTEM`, the writer as actor, shown for 7 days. The team routes write through the same function.

How this differs from Django:

- Rows are written in the producer's transaction, so an action that rolls back leaves no notification.
- One `INSERT` writes a note for every recipient. Django's task review wrote them one at a time in a loop.
- Text is cut to the column widths (title 50, description 200, button 10, link 100 characters; announcements 100, 300 and 100), so no text can make the write fail.

Django's typed `NotificationService.dispatch` (templates, dedupe keys, push for eligible types) has no producer in wave 2. It is ported together with its first producer.

## Roles

Every feed route needs a login and works only on the caller's own rows and the broadcasts that reach the caller. No role widens or narrows the feed: a broadcast's audience is decided by the caller's verified organisations, LEARNER IG links and event links (see [feed.md](feed.md#audience)).

The team routes and the push admin routes need `team_notify.manage`: verified Admins, or holders of the Push Notifications capability ([team.md](team.md#access)). Changing the push settings needs `push_config.write` (verified Admins). Devices and push settings are the caller's own ([push.md](push.md)).

## Depends on

`platform` (auth, envelope, Django cache, date parsers, paging helpers, SQL binds, permissions and capabilities, audit rows). Schema: `db-scripts` alter 1.99 on `rust-migration` (unique receipt key, `broadcast_notification (expires_at)` index).
