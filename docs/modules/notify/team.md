# Team announcement tools (`team/`)

The dashboard's Team Notifications page uses these routes to list, write, edit and delete announcements, send one to everyone, and read the team activity log. The app's team screen sends announcements through `admin/broadcast/`.

## Routes

| Method | Path | Django view | Module |
|---|---|---|---|
| GET | `notification/broadcast/list/all/` | `BroadcastNotificationListAPI` | `list.rs` |
| POST | `notification/broadcast/create/` | `BroadcastNotificationCreateAPI` | `write.rs` |
| PATCH | `notification/broadcast/update/id/{id}/` | `BroadcastNotificationUpdateAPI` | `write.rs` |
| DELETE | `notification/broadcast/delete/id/{id}/` | `BroadcastNotificationDeleteAPI` | `delete.rs` |
| DELETE | `notification/broadcast/delete/all/` | `BroadcastNotificationDeleteAllAPI` | `delete.rs` |
| POST | `notification/admin/broadcast/` | `AdminBroadcastDispatchAPI` | `send.rs` |
| GET | `notification/activity-log/` | `ActivityLogAPI` | `activity.rs` |

## Access

Every route needs `team_notify.manage`: a verified Admin, or a user an Admin gave the Push Notifications capability on the dashboard's dynamic management page. Anyone else gets 403 "You do not have permission to access this resource." Capability grants are cached for 60 seconds under Django's version key, so a change on the dashboard reaches both servers at once ([capabilities](../platform/README.md)).

## The list

The list shows every announcement, including event, circle and system ones, newest first (`created_at`, then id). Each row:

| Field | Value |
|---|---|
| `id` | hyphenated uuid |
| `title`, `description`, `url`, `target_type`, `target_id` | as stored |
| `target_details` | `{type, name}`. The name is "Global (All Users)" for a global row, the campus, IG, "campus — IG" chapter or event title for the others, "Unknown Campus (id)" (and so on) when the target is gone, and null without a target id |
| `source` | `team`, `learning_circle`, `event`, `project` or `system`, worked out from `notif_type` and `target_type` |
| `created_by`, `created_by_name` | the writing account |
| `created_at`, `expires_at` | DRF datetimes (`Z`) |

It takes these filters, checked in this order, on both the bare list and the paged one (the count too):

| Parameter | Effect |
|---|---|
| `search` | the title or description contains the text (`%` and `_` match themselves) |
| `status` | `live` (expires later than now) or `expired`, else 400 "status must be live or expired" |
| `source` | one of the `source` values, else 400 "source must be one of team, learning_circle, event, project, system". The filter is the same rule as the row's `source`, so every row it returns carries that label (W2-NTF-40) |

Blank values are ignored. The filters follow Django PR #3538 (`fix/push-outreach-audit`), not yet merged when they were ported.

Without `page` and `page_size` the answer is the bare list. With either one it is `{count, page, page_size, results}`, where `page_size` is capped at 100, as in the feed. Django looked up each row's target name with its own query. Here one query per target type covers the whole page (W2-NTF-7).

## Writing announcements

`create` writes a global announcement with no type (`category` `SYSTEM`). It needs `title` (at most 100 characters), `description` (at most 300) and `expires_at` (ISO date or datetime; an offset is converted to UTC). `url` is optional. `update` takes any of these fields. Field errors come back as Django's: `message.general[0]` is `{field: [messages]}`. Both routes answer with the row in list form.

`admin/broadcast/` sends to everyone. It writes one `ADMIN_BROADCAST` row (target `global`, category `ADMIN`, context `{title, body}`), which expires after `expires_in_days` (1 to 90, default 7). Its log row counts every active user except the sender.

Each change writes one `system_action_log` row ([audit](#the-activity-log)). An edit that changes nothing writes none.

## The activity log

Every write above logs its action with the state before and after: `NOTIF_BROADCAST_CREATE`, `_SEND`, `_UPDATE`, `_DELETE` or `_DEL_ALL`. The push routes log `PUSH_*` rows. `new_data._audit` keeps the actor's team roles (Admins, Fellow, Associate, in that order), the audience size or label, and the title. `remarks` sums these up, for example "Admins + Fellow · 1,204 people".

`activity-log/` lists those rows newest first. It is paged like every list (`pageIndex`, `perPage`, `sortBy=created_at`). It accepts these filters:

| Parameter | Effect |
|---|---|
| `action` | one of the ten actions, else 400 "Unknown action" |
| `actor` | a muid, compared exactly (the column's collation ignores case and accents) |
| `from`, `to` | `YYYY-MM-DD` UTC days, `to` inclusive. Anything else is 400 "Dates must be YYYY-MM-DD" |

Each item has the action's label, the actor's name and muid, the roles, a title (the deleted count for a delete-all, "Push settings" for a settings change), the stored data without `_audit`, and, for a campaign row, its live `status` and counts from `push_campaign`. All campaigns on a page are read in one query.

## Changes from Django

| Number | Django | Rust |
|---|---|---|
| W2-NTF-25 | Any announcement could be edited or deleted, including event, circle and system ones, and delete-all removed all of them | Only team announcements (`source` `team`: sent with `admin/broadcast/`, or a global row from `create`) can be edited or deleted. Others answer 400 "Only team announcements can be edited or deleted". Delete-all removes only team announcements |
| W2-NTF-24 | A link could be any text, including `javascript:` and `data:` URLs | A link must be an `https://` URL on any host, or an app path starting with `/`. Anything else is a field error: "Enter an https:// link or an app path starting with /." The dashboard and the app open only these two kinds, so a refused link could never have opened |
| W2-NTF-3 | `redirect_url` allowed 255 characters into a 100-character column: 500 from 101 | At most 100 characters, a field error (Django PR #3538 makes the same fix) |
| W2-NTF-40 | (Django PR #3538) The `source` filter's exact comparisons follow the column collation and ignore case (its `startswith` ones run as `LIKE BINARY`), while the row's label compares in Python, exactly. So a row whose type is `admin_broadcast`, or that has no type and a target such as `GLOBAL` or `Campus`, was listed under `team`, `learning_circle` or `project` and left out of `system`, while its label says `system` | The filter is the label's own rule, compared byte for byte, with `_` matched literally |
| W2-NTF-19 | A double click sent the announcement twice | The same title and body from the same sender within 60 seconds is refused: "This announcement was sent a moment ago" |
| W2-NTF-26 | No limit on sends to everyone | One sender sends at most 5 in 24 hours: "You can send at most 5 announcements to everyone in 24 hours". Both checks read the activity log under a lock on the sender, so deleting an announcement does not reset them |
| W2-NTF-8 | Delete-all counted, listed and deleted in separate statements, so a row written in between was deleted without being counted or logged | One transaction locks the rows, deletes them with their receipts and logs the count |
| W2-NTF-32 | (Rust, before release) Delete-all deleted by its filter after locking, so under READ COMMITTED an announcement written in between was deleted without being counted or logged | The deletes name the locked rows by id: a row written meanwhile stays |
| W2-NTF-1 | An id that is not a uuid gave 500 | 400 "Broadcast notification not found", as for an unknown id |
| W2-NTF-21 | Only the 32-digit stored form was found | A hyphenated legacy row is found too |
| W2-NTF-30 | The `actor` filter looked the muid up among active users only, so a suspended team member's changes disappeared from a filtered log | Suspended actors are found too |
| W2-NTF-31 | `to=9999-12-31` gave 500 | No upper bound |
| — | With fewer than 500 active users, `admin/broadcast/` wrote one personal row per user. Only a local copy of the database is that small | Always the one broadcast row |
| — | A sender who no longer exists made `admin/broadcast/` answer success and write nothing | 400 "User not found", as `create` answers |

Parity checks W2-NTF-1, 3, 19, 24, 25 and 31 with rules that also check the rows behind each difference (`tools/paritylib/wave2/rules_team.py`). The API tests cover the others ([parity](../../operations/parity.md)).

A team change reaches cached badges within their 60 seconds ([feed](feed.md)).
