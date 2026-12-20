# Notify (`crates/notify`)

The notify module owns notifications: each user's feed, the unread badge, read and archive marks, broadcast administration, push devices, push preferences and campaigns, and, later in wave 2, the library other crates call to write a notification.

Wave 2 ports it in three parts. This page lists what is served today.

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

## Roles

Every feed route needs a login and works only on the caller's own rows and the broadcasts that reach the caller. No role widens or narrows the feed: a broadcast's audience is decided by the caller's verified organisations, LEARNER IG links and event links (see [feed.md](feed.md#audience)).

The team routes and the push admin routes need `team_notify.manage`: verified Admins, or holders of the Push Notifications capability ([team.md](team.md#access)). Changing the push settings needs `push_config.write` (verified Admins). Devices and push settings are the caller's own ([push.md](push.md)).

## Depends on

`platform` (auth, envelope, Django cache, date parsers, paging helpers, SQL binds, permissions and capabilities, audit rows). Schema: `db-scripts` alter 1.99 on `rust-migration` (unique receipt key, `broadcast_notification (expires_at)` index).
