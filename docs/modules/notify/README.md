# Notify (`crates/notify`)

The notify module owns notifications: each user's feed, the unread badge, read and archive marks, broadcast administration, push devices, push preferences and campaigns, and the libraries other crates call to write a notification.

Wave 2 ports it in three parts plus that library. This page lists what is served today.

| Part | Routes | Status | Page |
|---|---|---|---|
| Feed | `notification/`, `unread-count/`, `read-all/`, `read/`, `delete/all/`, `{id}/read/`, `{id}/archive/`, `{id}/` | served | [feed.md](feed.md) |
| Team | `notification/admin/broadcast/`, `broadcast/list/all/`, `broadcast/create/`, `broadcast/update/id/{id}/`, `broadcast/delete/id/{id}/`, `broadcast/delete/all/`, `activity-log/` | served | [team.md](team.md) |
| Push | `push/devices/`, `opened/`, `preferences/`, `admin/config/`, `admin/campaigns/`, `admin/campaigns/{id}/`, `admin/campaigns/{id}/cancel/`, `{id}/send/`, `admin/test/`, `admin/stats/`, `admin/audience-options/` | served | [push.md](push.md) |

## Shared pieces

| File | What it holds |
|---|---|
| `audience.rs` | `VISIBLE`: the one SQL term that says which broadcasts a user sees, and `visible_args` to bind it. The feed, the badge and every mark use it, so they cannot disagree. |
| `ids.rs` | `NotifId`: a notification id read as Python's `uuid.UUID` reads it (hyphens, braces, `urn:uuid:`, any case). It keeps the 32-digit hex form, which Django stores, and the hyphenated form, which rows written before 2023-07-27 may have. |
| `feed/sync.rs` | Writes broadcast receipts (`broadcast_notification_read`): one upsert for one broadcast, and a three-step bulk write for many. |
| `paging.rs` | `page` and `page_size` as the notification views read them (capped at 100), and the row offset of a page. The feed and the team list use it. |
| `links.rs` | The link rule for announcements: an `https://` URL or an app path (W2-NTF-24). |
| `write.rs` | The plain-row library producers call (see below). |
| `dispatch/` | Django's typed notifications (see below). |

## Writing a notification (`write.rs`)

Wave 2's producers (IG lead and mentor grants, IG request decisions, IG task review, impact projects) write Django's two plain kinds:

- **Personal rows** (Django's `NotificationUtils.insert_notification`): `Outbox::personal` writes one note to each distinct recipient, and `Outbox::personal_each` one note of its own to each recipient (the worker's expiry jobs name each posting or tier), in one `INSERT` per batch. The rows have type `LEGACY` and category `SYSTEM`, and the link goes into both `url` and `redirect_url`. They are never pushed. `Outbox::commit` commits the producer's transaction and then drops each recipient's badge cache (`:1:notif:unread:<id>`), as Django's `on_commit` does.
- **Announcements** (Django's `BroadcastUtils.create_broadcast`): `broadcast` writes one `broadcast_notification` row. `Broadcast::plain` gives Django's defaults: category `SYSTEM`, the writer as actor, shown for 7 days. The team routes write through the same function.

How this differs from Django:

- Rows are written in the producer's transaction, so an action that rolls back leaves no notification.
- One `INSERT` writes a note for every recipient. Django's task review wrote them one at a time in a loop.
- Text is cut to the column widths (title 50, description 200, button 10, link 100 characters; announcements 100, 300 and 100), so no text can make the write fail.

## Typed notifications (`dispatch/`)

Wave 4's producers (events, circles, projects, karma, then mentors and interns) write Django's typed notifications: `NotificationService.dispatch` (`api/notification/service.py`, `types.py`, `templates.py`, `audience.py`). A producer builds a `Dispatch` and hands it to the `Outbox` of its transaction:

```rust
let mut out = notify::dispatch::Outbox::new(&core);
let d = Dispatch::new(Kind::LcInvite, Audience::Users(ids), json!({"lc_name": name})).about(&circle_id).by(&actor_id);
out.dispatch(&mut tx, &d).await?;
out.commit(tx).await?; // commits, then drops badges and queues pushes
```

| File | What it holds |
|---|---|
| `kind.rs` | `Kind`: every Django `NotificationType` (47) and `COMPANY_DETAILS_CHANGED` (companies, owner ruling Q7: admins hear of a verified company's legal-detail edits; no push), with its category, entity type, push eligibility and broadcast lifetime (3 days for `EVENT_CANCELLED`, else 7). Later lanes never edit it. |
| `template.rs` | Django's in-app title and body per type, the rotating push versions of seven types, and `format`, which fills a template as Python's `str.format(**context)` does. Text that does not render sends nothing (Django logged it and returned). |
| `recipients.rs` | `Audience`: one user, users, Admins, a circle's members or leads, an event's audience (by organiser type), the users interested in an event, everyone, and the learners of media-content IG links. Each is one query. |
| `message.rs` | `Dispatch` (type, audience, context, entity, occurrence, actor, entity type, deep link, expiry) and `Sent` (what was written). |
| `rows.rs` | The personal rows: one lookup of the keys already written and one `INSERT` for every row of a batch. |
| `push.rs` | The queued push: `mu_celery.push_tasks.send_activity_push` with Django's arguments (`[type, category, user ids, title, body, None, dedupe key, data]`, `variant` keyword). |

How a dispatch is written:

1. The type's in-app text is rendered.
2. An audience with a shared form (an event's audience, its interested users, everyone) of `BROADCAST_THRESHOLD` (500) or more recipients gets one `broadcast_notification` row (`NOTIFICATION_BROADCAST_THRESHOLD`, settings.py:358), with the type, the entity and the dedupe key; a key used before answers the row it wrote. The writer is the actor or else `SYSTEM_ADMIN_ID`, and must be an active account. Broadcasts are never pushed, as in Django.
3. Otherwise each recipient gets one `notification` row per dedupe key `<TYPE>:<entity>:<occurrence>` (occurrence `1` by default; no key without an entity). The rows are written by `SYSTEM_ADMIN_ID`.
4. `Outbox::commit` commits the transaction, drops each recipient's badge cache and, when FCM is set up, queues one push per eligible type whose switch (`push/config` `types`) is on. A queued push that fails is logged; the action has already committed.

`Outbox::dispatch_all` writes many dispatches with one active check for all named users, one dedupe lookup and one insert. `platform::celery::Broker::hand_off_all` queues all pushes of one commit in one background task.

How this differs from Django:

| Number | Change |
|---|---|
| W4-NTF-1 | Every audience reaches active accounts only, and the broadcast threshold counts exactly the recipients (without the actor). Django left suspended accounts in the link-based audiences (circles, IGs, campuses, interested users) and took one off the count for the actor whether or not the actor was in the audience. |
| W4-NTF-2 | An event whose organiser reaches everyone (admin, partner or any other organiser that is not campus, IG, campus IG or company) broadcasts to everyone once it has 500 recipients. Django broadcast only admin events and wrote a personal row to every user for the others. |
| W4-NTF-3 | Fixed (security; the Admins audience follows the rule that grants Admin access). |
| W4-NTF-4 | A recipient whose account is erased after the audience was read is left out, personal and typed rows alike: the write reads the recipients' rows with the shared lock the foreign key check takes. Django's insert failed on the foreign key, and with it the producer's action (500). |
| Not numbered | Rows are written in the producer's transaction, not on commit: a rollback leaves no row and queues no push, and a write that fails fails the action instead of failing after it committed. |
| Not numbered | A dedupe key already written queues no second push. Django queued it and let the worker drop it. |
| Not numbered | When `SYSTEM_ADMIN_ID` is unset or names no account, a personal row is written by the actor, else by its recipient. Django's insert failed. |

## Roles

Every feed route needs a login and works only on the caller's own rows and the broadcasts that reach the caller. No role widens or narrows the feed: a broadcast's audience is decided by the caller's verified organisations, LEARNER IG links and event links (see [feed.md](feed.md#audience)).

The team routes and the push admin routes need `team_notify.manage`: verified Admins, or holders of the Push Notifications capability ([team.md](team.md#access)). Changing the push settings needs `push_config.write` (verified Admins). Devices and push settings are the caller's own ([push.md](push.md)).

## Depends on

`platform` (auth, envelope, Django cache, date parsers, paging helpers, SQL binds, permissions and capabilities, audit rows). Schema: `db-scripts` alter 1.99 on `rust-migration` (unique receipt key, `broadcast_notification (expires_at)` index).
