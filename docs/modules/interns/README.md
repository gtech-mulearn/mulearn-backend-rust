# Interns (`crates/interns`)

Interns belong to a team for a stint: a tenure from a join date to an end date. During the stint they log a timesheet each day, work on tasks, ask for leave, and send a monthly review. Each team's Lead writes the team's guild minutes. Part 1 ports Django `api/dashboard/intern/`: 38 operations, the uncalled minutes API and the duplicate mounts included. It also builds the membership service, the only writer of Intern and Intern Lead links. Part 2 ports `api/dashboard/intern/manage/` (`manage-interns/`): 36 operations where Admins and Intern Leads manage interns, teams, tasks, leave and reviews. Nothing of the intern API stays on Django; the Python crons stay in Python. Every row and column the crons read is written as Django writes it.

## Routes

Every path is under `/api/v1/dashboard/intern/`. Without a token, every route answers Django's 403 "Invalid token header". A bad or expired token, or a suspended account, gets 403 + `statusCode: 1000`. A caller without the route's permission gets 403 with the permission message. "Working" means a current membership row inside its tenure today in India, not INACTIVE, held through a verified Intern or Intern Lead link.

| Method | Path | Access | Django view |
|---|---|---|---|
| GET, POST | `timesheets/` | `intern.self`; writes need a working membership | `InternTimesheetAPI` |
| GET | `timesheets/prefill/`, `today/`, `history/` | `intern.self` | `InternTimesheetPrefillAPI`, `InternTimesheetTodayAPI`, `InternTimesheetHistoryAPI` |
| GET, PATCH | `timesheets/{id}/` | `intern.self`, own rows | `InternTimesheetAPI` |
| GET, POST | `monthly-reviews/` | `intern.self` | `InternMonthlyReviewAPI` |
| GET | `monthly-reviews/prefill/`, `current/`, `history/` | `intern.self` | `InternMonthlyReviewPrefillAPI`, `…CurrentAPI`, `…HistoryAPI` |
| GET, PATCH | `monthly-reviews/{id}/` | `intern.self`, own rows | `InternMonthlyReviewAPI` |
| GET | `overview/status/`, `overview/activity/`, `overview/leaderboard/top/` | `intern.self` | `overview_views.py` |
| GET | `leaderboard/`, `leaderboard/me/` | `intern.board` | `InternLeaderboardAPI`, `InternLeaderboardMeAPI` |
| GET | `tasks/mine/`, `tasks/{id}/detail/` | `intern.self`, own tasks | `InternTaskMineAPI`, `InternTaskDetailAPI` |
| PATCH | `tasks/{id}/`, `tasks/{id}/submit/` | `intern.self`, own tasks, working | `InternTaskSubmitAPI` |
| GET, POST | `leave/` | `intern.self`; a request needs a working membership | `InternLeaveRequestAPI` |
| GET | `leave/history/`, `leave/balance/` | `intern.self` | `InternLeaveHistoryAPI`, `InternLeaveBalanceAPI` |
| GET, PATCH | `leave/{id}/`, `leave/{id}/cancel/` | `intern.self`, own rows | `InternLeaveRequestAPI` |
| GET | `team/members/` | `intern.self`, working | `InternTeamMembersAPI` |
| GET | `teams/` | `intern.board` | `InternTeamListAPI` |
| GET | `minutes/`, `minutes/{id}/` | `intern.minutes_read`; a member reads their working team's minutes, Admins read all | `minutes_views.py` |
| POST | `minutes/` | `intern.manage`; a Lead writes their own team's minutes, Admins write any active team's | `minutes_views.py` |
| PUT, DELETE | `minutes/{id}/` | `intern.manage`, same scope | `minutes_views.py` |

Every other method answers the platform's 405 envelope. That includes ten combinations that always failed on Django: `PATCH timesheets/`, `POST timesheets/{id}/`, `POST leave/{id}/`, `POST leave/{id}/cancel/`, `PUT minutes/`, `DELETE minutes/` and `POST minutes/{id}/` (W4-INT-11), and `PATCH monthly-reviews/`, `POST monthly-reviews/{id}/` and `PATCH leave/` (W4-INT-12).

## Behaviour

### Timesheets and tasks

- There is one timesheet per intern per day. A write locks the user row first, and the unique key answers a second submit with 409 "Timesheet for this date already exists.". A submit also writes the `DAILY_LOG` Quest Log row with 0 karma (`#intern-daily-log`).
- Task entries take the same statuses as a task submit (W4-INT-13). Each change of task status stamps `updated_at` and `updated_by` (W4-INT-15). An edit needs `edit_reason`, keeps `entry_date`, and writes an `INTERN_TIMESHEET_EDIT` audit row. Sending `task: null` sets the task back to `NOT_STARTED` (W4-INT-29).
- An intern whose row is `ON_LEAVE` cannot submit, and the prefill answers `{"tasks": [], "on_leave": true}`.
- A task submit stores `output_link` only when it is an absolute http or https URL of at most 500 characters (F-Q5, W4-INT-3). A verified task cannot change. The write locks the task row and writes an `INTERN_TASK_UPDATE` audit row.

### Leave

- The server works out `duration_days` as `end − start + 1`, whatever the body sends (F-Q6, W4-INT-6).
- A request is refused when it is backdated before the program, past the end of the tenure, more than 30 days in the past or 90 days ahead, longer than 30 days, or overlapping a pending or approved request. The user row is locked while these checks run (W4-INT-22). "Today" here is the UTC date, as on Django (W4-INT-17). Each request writes an `INTERN_LEAVE_REQUEST` audit row.
- The balance sums the stored `duration_days` of approved requests by type, WFH included. Only a pending request can be cancelled (`{"action": "cancel"}`).
- Working from home is not leave (F-Q7, W4-INT-20). The monthly review's `leave_days` leaves WFH out, and no Rust route refuses a timesheet because of WFH. `ON_LEAVE` is set by the Python cron. The wave 5 worker must not set it for WFH.

### Monthly reviews

- The window is worked out by the server, and a review is accepted only while it is open. `leave_days` counts approved leave clipped to the month.
- A rejected review is replaced as a whole and goes back for review. A pending or approved review answers 409. The unique key `(user_id, year, month)` answers a racing second submit with 409.

### Overview, leaderboard and team

- **Overview status (F-Q8, W4-INT-18):** `total_interns` counts the caller's team (current members holding a member role). `join_date` comes from the membership row. `completed_tasks` counts verified tasks in the current team. `total_intern_karma` sums every Quest Log row of the caller's.
- **Activity:** the caller's Quest Log, newest first. A row shows the task's title only while that task is still assigned to the caller. Otherwise it shows a title for the source.
- **Leaderboard (F-Q3, W4-INT-7, W4-INT-24):** working members ranked by all-time intern karma, then name, then id. Suspended people are left out. Pages are cut in SQL. Bad `page` or `page_size` values answer "page and page_size must be numbers.", and `page_size` is clamped to 1–100. `leaderboard/me/` answers "Not found in leaderboard." for anyone not ranked.
- **Team:** the caller's working team and its working members, with `is_lead` read from a verified link. `teams/` lists the active teams.

### Guild minutes (F-Q4, W4-INT-4, W4-INT-28)

- `guild` is the name of an active team. A write is checked against the teams in the caller's scope.
- A minute outside the caller's scope answers "Guild minute not found.". A team that is made inactive drops out of every scope, and so do its minutes.
- Only one set of minutes is kept per team per date. The check runs with the team row locked. A bad `?date=` answers 400 (W4-INT-16).

## Manage routes (`manage-interns/`)

Every path is under `/api/v1/dashboard/manage-interns/` and takes `intern.manage` (Admins and Intern Leads) unless it says Admins. The caller's scope is read once per request (W4-INT-25): an Admin manages every team, a Lead the team they lead now, and a Lead with no current team manages no one. A row outside the scope is "not found", with Django's text.

| Method | Path | Notes | Django view |
|---|---|---|---|
| GET, POST | `interns/` | list (search, `team_id` for Admins, `status`, sort); onboard by `mu_id` or `user_id` into the caller's team | `ManageInternAPI` |
| GET, PATCH, DELETE | `interns/{user_id}/` | stints; `status` with a reason, `is_lead` (Admins), `end_date`; deactivate with a reason | `ManageInternAPI` |
| POST | `interns/reassign/` | Admins; `user_ids`, `team_id`, `end_date` | `ManageInternReassignAPI` |
| GET | `interns/export/`, `status/` | CSV (gzip) and counts per status | `ManageInternExportAPI`, `ManageInternStatusAPI` |
| GET, POST | `interns/import/template/`, `interns/import/` | workbook under `excel_file` | `ManageInternBulkImportTemplateAPIView`, `ManageInternBulkImportAPI` |
| GET, POST | `teams/` | list (`include_inactive`); create (Admins) | `InternTeamAPI` |
| GET, PATCH, DELETE | `teams/{team_id}/` | read (Admins); edit (a Lead: their team's description); deactivate (Admins, 409 while it has members) | `InternTeamAPI` |
| POST | `teams/{team_id}/activate/` | Admins | `InternTeamActivateAPI` |
| GET, POST | `tasks/` | list; create | `ManageInternTaskAPI` |
| GET, PATCH, DELETE | `tasks/{task_id}/` | read, edit, delete (not a verified task) | `ManageInternTaskAPI` |
| POST | `tasks/{task_id}/verify/` | karma for a COMPLETED or WAITING_FOR_REVIEW task | `ManageInternTaskVerifyAPI` |
| GET | `tasks/by-intern/{muid}/` | one intern's tasks | `ManageInternTasksByInternAPI` |
| GET | `leave/`, `leave/{leave_id}/` | the team's requests | `ManageInternLeaveAPI` |
| PATCH | `leave/{leave_id}/review/` | `approve` or `reject`, `review_note` | `ManageInternLeaveReviewAPI` |
| GET | `reviews/timesheets/`, `reviews/monthly/` | lists | `InternTimesheetListAPI`, `InternMonthlyReviewListAPI` |
| GET, PATCH | `reviews/timesheets/{id}/review/` | a note only: timesheets need no approval | `InternTimesheetReviewAPI` |
| GET, PATCH | `reviews/monthly/{id}/review/` | `approve` or `reject` | `InternMonthlyReviewReviewAPI` |
| GET | `reviews/timesheets/missing/`, `.../export/`, `reviews/monthly/missing/`, `.../export/` | who has not submitted a day's timesheet or a month's review | `review_views.py` (`...MissingAPI`, `...MissingExportAPI`) |

Nine pairs that always failed on Django answer the platform's 405: `POST tasks/{id}/`, `PATCH tasks/`, `DELETE tasks/` (W4-INT-11), and `POST`, `PATCH`, `DELETE` on the `interns/` and `teams/` pairs (W4-INT-12).

- **Writes** lock the person's user row, then their membership, and go through the membership service. After the commit the people's cached roles are cleared and Discord hears of each Intern or Intern Lead link added or removed.
- **Leads** never change another Lead or themselves, make Leads, rename teams or reassign. Nobody reviews their own leave, timesheet, monthly review or task (W4-INT-2).
- **Tasks:** `status` is one of the task statuses (W4-INT-14); `output_link` is http or https (W4-INT-3); the hashtag is `#intern-{team code}-{slug}`; verification has a karma cap and a task-state check (W4-INT-1). A status change on a verified task takes the verification and its karma back. Edits write an `INTERN_TASK_UPDATE` audit row.
- **Leave review** writes `INTERN_LEAVE_REVIEW`. Approving leave that covers today sets the intern ON_LEAVE, unless it is WFH (W4-INT-20).
- **Import** reads one workbook within the sheet limits (2 MiB, 500 rows; W4-INT-8), one transaction per row, and lists each refused row with its reason. Duplicates are found by the resolved user, not the typed μID (W4-INT-23).
- **Missing reports** cover at most 92 days or 24 months per export. WFH days count as working days (W4-INT-20).
- `crates/interns` depends on `notify` (task karma notices) and `zip`, and not on `users` or `tasks`: `tasks` reaches `users` through `events`, and `users` calls `interns::membership`, so `tasks::karma` stays out of reach. The intern karma rows are written here.

## The membership service (`interns::membership`)

`onboard`, `promote`, `remove_lead` and `deactivate` run on the caller's transaction:

1. Lock the person's user row, then their membership rows, then the team row when the person joins one.
2. Write the membership row and the verified, active Intern or Intern Lead links.
3. Write one `intern_history` row per change, all in the same transaction.

Refusals carry Django's text. The `Changed` value that a step returns is synced after the commit: it calls `invalidate_many` for the people's cached roles, then sends `core.webhooks.bulk_role(update|delete, title, ids)` to Discord for each link added or removed (F-Q10, W4-INT-10). The manage routes, the user admin edit, the role verification flow and the roles grants call it; `on_roles_lost` is the one cleanup when a role link goes.

## Data

- **Reads and writes:** `user_intern_team_link`, `intern_teams` (locks only), `intern_daily_timesheet`, `intern_task`, `intern_leave_request`, `intern_monthly_review`, `intern_guild_minute`, `intern_karma_activity_log`, `intern_history`, `user_role_link`, `system_action_log`.
- **Reads only:** `user`, `role`.

## Differences from Django

| # | Difference |
|---|---|
| W4-INT-1, W4-INT-2 | Fixed (details in the confidential notes) |
| W4-INT-3 | Fixed (details in the confidential notes) |
| W4-INT-4 | Fixed (details in the confidential notes) |
| W4-INT-6 | `duration_days` is computed by the server. |
| W4-INT-7 | Fixed (details in the confidential notes) |
| W4-INT-8 | An import reads at most 2 MiB and 500 rows. |
| W4-INT-9 | A reassignment reads and writes its people in a fixed number of queries, in user id order. |
| W4-INT-10 | Membership changes reach Discord after the commit. |
| W4-INT-11 | Seven combinations that answered 500 now answer 405. |
| W4-INT-12 | Three combinations that always answered 400 now answer 405. |
| W4-INT-13 | Timesheet task entries take only the statuses an intern may set. |
| W4-INT-14 | A manage task's `status` is one of the task statuses. |
| W4-INT-15 | Task status writes stamp `updated_at` and `updated_by`; so does a verification. |
| W4-INT-16 | A bad minutes `?date=` is a 400, not a 500. |
| W4-INT-17 | Matches Django: leave limits use the UTC date. |
| W4-INT-18 | Overview numbers follow F-Q8: team count, membership join date, verified tasks in the team. |
| W4-INT-19 | "approved" and "rejected" are spelled right. |
| W4-INT-20 | WFH is not leave in reviews, leave approval or the missing reports. The wave 5 worker must not set ON_LEAVE for it. |
| W4-INT-21 | Deactivating a team writes a history row for each membership it ends. |
| W4-INT-22 | The leave overlap check runs with the user row locked. |
| W4-INT-23 | Import duplicates are found by the resolved user. |
| W4-INT-24 | Leaderboard ties break on name, then id. Suspended people are left out. |
| W4-INT-25 | The caller's team is read once per request. |
| W4-INT-26 | Matches Django: the monthly prefill has no membership check. |
| W4-INT-28 | Minutes `guild` is the name of an active team, in the caller's scope. Minutes stored under the legacy guild names are seen by Admins only. Renaming a team leaves its old minutes under the old name. |
| W4-INT-29 | `PATCH timesheets/{id}/` with `task: null` sets the task back to `NOT_STARTED` instead of answering 500. |
| W4-INT-30 | `POST manage-interns/tasks/` ignores an `id` in the body; Django let the caller pick the new task's id. |
| W4-INT-31 | A minutes write locks only its own team's row, so it never waits on, or deadlocks with, writes to other teams. |

Bodies that are not a JSON object answer 400 where Django raised a 500.

## Tests

- **Unit and doctests:** `cargo test -p interns`.
- **API tests:** `crates/server/tests/api/interns/`. They cover access per route and role, the 405s, the membership service row by row (links, history, the Discord fake, the role cache), timesheets, reviews, leave, tasks, overview, the leaderboard, team and minutes; and for the manage routes (`manage_*.rs`) access per route (Admin, Lead of the team and of another, Intern, learner), onboarding, edits, deactivation, reassignment, import, teams, tasks, leave and review workflows and the missing reports.
- **Mutants:** `w4_interns.py`, `w4_interns2.py`.
