# Learning circles (`crates/circles`)

The learning circles module owns circles, their members and leads, invitations and join requests, meetings, attendance, reports and the four circle karma tasks. Django serves them under `api/dashboard/learningcircle/` (`learningcircle_views.py`, `learningcircle_serializer.py`). Rust serves 50 method and path pairs, including Django's aliases; 11 pairs Django routes but cannot serve answer 405.

## Routes

All paths are under `dashboard/learningcircle/`.

| Part | Routes | Access | Module |
|---|---|---|---|
| Catalogue | `list/`, `create/` (GET) | login | `circles::list` |
| Create | `list/`, `create/` (POST) | login, with a verified link to the organisation | `circles::write` |
| One circle | `info/{id}/`, `edit/{id}/`, `delete/{id}/` (GET) | login | `circles::detail` |
| Edit, delete | `info/{id}/`, `edit/{id}/`, `delete/{id}/` (PUT, DELETE) | the circle's creator | `circles::write` |
| Roster | `members/{id}/` (GET) | anyone (public) | `circles::roster` |
| The caller's circles | `user-circles/` (GET) | login | `membership::mine` |
| Join requests | `join/{id}/` (POST; GET, PATCH) | login; a lead or the creator | `membership::join` |
| Invitations | `invite/{id}/`, `members/add/{id}/` (POST), `invite/sent/{id}/` (GET) | a lead or the creator | `membership::invite` |
| Answering an invitation | `invite/status/`, `invite/status/{link_id}/` (GET, POST) | the invitee | `membership::answer` |
| The lead, leaving, removal | `transfer-lead/{id}/` (POST), `leave/{id}/`, `members/remove/{id}/` (DELETE) | a lead or the creator; a member | `membership::members` |
| Meetings | `meeting/create/{id}/` (POST), `meeting/edit/{id}/`, `meeting/delete/{id}/` (PUT, DELETE) | a lead or the creator | `meetings::write` |
| One meeting | `meeting/info/{id}/` (GET) | login | `meetings::info` |
| Feeds | `meeting/list/{id}/` (GET), `meeting/list/` (GET), `meeting/list-public/` (GET) | anyone; login; anyone | `meetings::feeds` |
| Attendance | `meeting/rsvp/{id}/` (POST, DELETE), `meeting/join/{id}/`, `meeting/leave/{id}/` (POST joins, DELETE leaves) | a member (leaving: any login) | `meetings::attend` |
| Attendee report | `meeting/attendee-report/{id}/` (GET, POST, DELETE) | an attendee who joined | `reports::attendee` |
| Minutes | `meeting/report/{id}/` (GET; POST, DELETE) | the meeting's creator or a lead; the meeting's creator | `reports::meeting` |
| Export | `meeting/report/export/{id}/` (GET) | the meeting's creator or a lead | `reports::export` |

The 405 pairs: PUT and DELETE on `create/` and `list/`; POST on `info/{id}/`, `edit/{id}/` and `delete/{id}/`; PUT and DELETE on `meeting/create/{id}/`; POST on `meeting/edit/{id}/` and `meeting/delete/{id}/`.

## Behaviour

- **Circles.** A create takes `ig` (an active interest group), `org` (an organisation the caller holds a verified link to), `title` and `description` (at most 1000 characters). It writes the circle, the creator's accepted lead link, the `#lc-create` karma and, with an organisation, the campus announcement (Django's texts), in one transaction. An edit is partial; an `ig` or `org` equal to the stored one is not checked again. A delete takes the creation karma back, deletes the circle (its links, meetings and attendees follow by the foreign keys) and writes a `CIRCLE_DELETE` audit row, in one transaction.
- **The catalogue** is paged, newest first, then id, filtered by `ig`, `status` (`joined`, `pending`, `not_joined`) and searched in the title. Each card shows up to four members, leads first. **One circle** shows its details, cached `rank` and `total_karma`, and `next_meetup`: the newest meeting that has not ended, else the next date of a recurring last meeting.
- **The roster** lists the owner (the earliest lead, else the creator) and the accepted members, each once, by `ig_karma` then by when they joined.
- **Membership.** A user has at most one live link to a circle. Every write locks the caller, then the circle, then reads the pair's links. A refused user may ask again; the refused link is replaced. Leads list, accept and refuse requests, and may refuse (revoke) an invitation. `invite/` and `members/add/` both send an invitation the invitee accepts or refuses on `invite/status/`; each lead may send 50 a day. The lead changes only through `transfer-lead/`. The lead cannot leave before transferring; a leaving or removed member's links all go.
- **Meetings.** A create takes the meeting body (`title`, `meet_time`, `duration` 1 to 24 hours, `mode` online or offline with the platform and `meet_link` (an `http(s)` URL, at most 100 characters), or the venue and coordinates, the recurrence and the report flag), writes the meeting with a fresh join code and the creator's attendee row, and tells the circle's members. An edit lays the sent fields over the stored meeting and checks the result. A delete removes the meeting.
- **Feeds.** `meeting/list/{id}/` lists a circle's meetings, newest first; `meeting/list/` the caller's feed, oldest first, with `saved` (RSVPs not joined) or `participated` (joined), never both, or a `category`; `meeting/list-public/` every meeting, newest first, filtered by `ig_id` and searched in the title, description and interest group name. `meet_link` is shown to the circle's members and creator and is `null` for everyone else. `meet_code` is shown on `meeting/info/` to the meeting's creator only.
- **Attendance.** An RSVP is made before the start and withdrawn up to 30 minutes before it, on either route. Joining needs the meeting to be running and its code (compared case aside), and gives `#lc-meet-join` once per meeting. A joined attendee cannot leave.
- **Reports.** An attendee who joined submits a report or a link (+2, `#lc-attendee-report`) and may withdraw it until the minutes are in. The meeting's creator submits the minutes, naming at least two attendees who joined and reported as an object of user ids to `true` or `false`; each approved attendee gets `#lc-meet-report` (+5), and a withdrawal takes it back. Writes lock the users in id order, then the meeting.
- **The export** is Django's CSV byte for byte before compression (Python `csv`, `\n` line ends, a `'` before a cell that starts with `=`, `+`, `-` or `@`), gzip-encoded, named after the meeting title and code.
- **Karma** goes only through `tasks::karma`, one award per user, task and entity: the circle for `#lc-create`, the meeting for the other three. **Notifications** go through `notify::dispatch` with Django's texts: `LC_JOIN_REQUEST`, `LC_JOIN_APPROVED`, `LC_JOIN_REJECTED`, `LC_INVITE`, `LC_MEMBER_LEFT`, `LC_MEMBER_REMOVED`, `LC_MEETING_SCHEDULED`.
- People lists, counts and karma removals cover active accounts (ADR 0012).

## Data

Reads `learning_circle`, `user_circle_link`, `circle_meeting_log`, `circle_meet_attendees`, `interest_group`, `organization`, `user_organization_link`, `user`, `karma_activity_log`, `task_list`. Writes `learning_circle`, `user_circle_link`, `circle_meeting_log`, `circle_meet_attendees`, `broadcast_notification`, `notification`, `karma_activity_log`, `wallet` and `system_action_log`. The `cached_*` columns are read only; a Python cron writes them.

## Differences from Django

| Number | Change |
|---|---|
| W4-LC-1 | The 11 pairs that always failed with a 500 answer 405. `GET invite/status/{link_id}/` answers the caller's own pending invitation, else "Invitation not found". |
| W4-LC-2 | An unknown circle is 400 "Learning Circle not found" on every route, the detail routes included. |
| W4-LC-3 | Lengths and shapes are checked against the columns: `meet_link` at most 100, `meet_place` 255, coordinates within a `FLOAT`, report texts and links their widths, `description` 1000. A text field that is not a string is "`<field>`: Not a valid string.". The minutes' `attendees` must map user ids to booleans. |
| W4-LC-4 | A meeting edit is partial: a field left out keeps its value. |
| W4-LC-5 | Links and attendee rows are read and written under the caller's, the circle's or the meeting's locks; a pair keeps one live link, and a user who asked to join is not invited too. |
| W4-LC-6 | A refused user may ask to join again (owner decision A-Q6). |
| W4-LC-7 | `created_at` is when a link or row was made; it no longer moves on every save. |
| W4-LC-8 | `next_meetup` is the newest meeting that has not ended, with its creator's name, and the recurrence is worked out in UTC. |
| W4-LC-9 | `is_approved` is read as Django reads it; nothing writes it. |
| W4-LC-10 | Karma goes through `tasks::karma` in the write's transaction. |
| W4-LC-11 | `ig_karma` sums every karma log on the group's tasks, as the cron does (owner decision A-Q8). |
| W4-LC-12 | Leaving an RSVP follows the 30-minute rule on both routes. The caller's default feed lists every meeting, as Django's query did. |
| W4-LC-13 | The join code is compared case aside. |
| W4-LC-14 | Lists read their members, attendees, pictures and karma in one query per page, never one per row. |
| W4-LC-15, W4-LC-16, W4-LC-17, W4-LC-18, W4-LC-19, W4-LC-20 | Changed; see the confidential discovery. |

Choices of the port:

| Choice | Detail |
|---|---|
| Order | Every list breaks ties by id. The roster's owner is the earliest lead. |
| `members/add/` | Answers "Invitation sent successfully". |
| New texts | "Only the invited user can accept an invitation", "User is already a member of this circle", "You cannot leave the Circle Meeting after joining it", "attendees must map each attendee's user id to true or false.", "Invitation not found", "Invitation fetched successfully", "You can only place a circle in an organization you are a verified member of.", "This user has already asked to join. Answer their join request instead.", and length texts prefixed with the field. |
| Inactive accounts | Do not count as attendees in the minutes and keep karma a withdrawal would take from active ones. |
| Export name | Keeps Unicode letters and marks of the title (Python's `isalnum` dropped some vowel signs); the gzip header's time is 0. |

## Tests

`crates/server/tests/api/circles/` (19 tests: access per route, exact bodies, consent on invitations, join karma once, delete taking karma back, the link and code masks, durations at the bound, the CSV bytes, the fixed invite status, the 405 pairs and the aliases). Pure helpers have unit tests and doctests in the crate.
