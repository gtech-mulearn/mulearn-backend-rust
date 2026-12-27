# Admin tools (`crates/admin`)

The admin crate ports four small Django apps that only staff use: dynamic management (`api/dashboard/dynamic_management/`), the error log viewer (`api/dashboard/error_log/`), task reports (`api/dashboard/task_report/`) and the Discord moderation pages (`api/dashboard/discord_moderator/`). They share no tables, so each is one module: `grants`, `error_log`, `task_report` and `discord`.

## Routes

Every path is under `/api/v1/dashboard/`. 30 operations, and the patch route also answers without its slash. Every other method on these paths answers 405 in the envelope.

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `dynamic-management/dynamic-role/`, `dynamic-role/create/` | `capability.view` | `DynamicRoleAPI.get` | `{data: [{type, roles: [{id, role}]}], pagination}` |
| POST | `dynamic-management/dynamic-role/`, `dynamic-role/create/` | `capability.grant` | `DynamicRoleAPI.post` | `{type, role}` |
| PATCH | `dynamic-management/dynamic-role/update/{type_id}/`, `dynamic-role/delete/{type_id}/` | `capability.grant` (a re-point) | `DynamicRoleAPI.patch` | message |
| DELETE | `dynamic-management/dynamic-role/update/{type_id}/`, `dynamic-role/delete/{type_id}/` | `capability.revoke` | `DynamicRoleAPI.delete` | message |
| GET, POST, PATCH, DELETE | the same four paths under `dynamic-management/dynamic-user/` | `capability.view`, `.grant`, `.grant`, `.revoke` | `DynamicUserAPI` | as above, with `users: [{dynamic_user_id, user_id, full_name, muid, email}]` and `{type, user}` |
| GET | `dynamic-management/types/` | `capability.view` | `DynamicTypeDropDownAPI.get` | the 18 type names |
| GET | `dynamic-management/roles/` | `capability.view` | `RoleDropDownAPI.get` | `[{id, title}]` |
| GET | `error-log/`, `error-log/tab/` | `error_log.view` | `LoggerAPI.get`, `ErrorTabAPI.get` | `[{id, timestamp, type, message, method, path, auth, body, traceback}]` |
| PATCH | `error-log/patch/{error_id}/` (also without the slash) | `error_log.edit` | `LoggerAPI.patch` | `"Updated patch list"` |
| GET | `error-log/graph/` | `error_log.view` | `ErrorGraphAPI.get` | `{heatmap, incident_info: {last_incident, time_since_then}, affected_users}` |
| GET | `error-log/{log_name}/` | `error_log.view` | `DownloadErrorLogAPI.get` | the file, as an attachment |
| GET | `error-log/view/{log_name}/` | `error_log.view` | `ViewErrorLogAPI.get` | the file's text |
| POST | `error-log/clear/{log_name}/` | `error_log.clear` | `ClearErrorLogAPI.post` | message |
| GET | `task-report/` | `task_report.view` | `TaskReportInfoView.get` | `[{id, reporter, offender, message_id, reason, proof_link, status, created_at, updated_at}]` |
| PUT | `task-report/{report_id}/` | `task_report.edit` | `TaskReportInfoView.put` | message |
| GET | `discord-moderator/tasklist/` | `discord.moderate` | `TaskList.get` | `{data: [{id, full_name, task_name, status, discordlink}], pagination}` |
| GET | `discord-moderator/pendingcounts/` | `discord.moderate` | `PendingTasks.get` | `{peer_pending, appraise_pending}` |
| GET | `discord-moderator/leaderboard/` | `discord.moderate` | `LeaderBoard.get` | `{data: [{name, count, muid}], pagination}` |

Not served (405), because Django always failed on them: PATCH and DELETE on the dynamic management list paths, GET and POST on their `update/{type_id}/` and `delete/{type_id}/` paths (16 pairs), PATCH `error-log/`, GET `error-log/patch/{error_id}/`, PUT `task-report/`, GET `task-report/{report_id}/` and GET `task-report/group-by-reporter/`.

`error-log/graph/` and `tab/` win over `error-log/{log_name}/`.

## Behaviour

### Grants (`grants`)

- A create reads `type` (one of the 18 names, matched exactly) and `role` (a role id) or `user` (an active account's muid or email). Every field's error is reported at once, in Django's words ("type field must not be left blank.", "Enter a valid type", "Enter a valid role", "Enter a valid user"); a duplicate grant is in `non_field_errors`. Unknown body keys are refused.
- A re-point reads `new_role` or `new_user`. The body is checked first, then the grant: an unknown grant is "Invalid Dynamic Role" / "Invalid Dynamic User", and pointing it at a role or account the type already names is "Dynamic Role already exists" in `general`.
- A revoke of an unknown grant is "Invalid Dynamic Role" / "Invalid Dynamic User".
- Writes go through `platform::capability::Change` (the role or account and the grant are locked, the row and its audit row are written in one transaction, and the cached grants are made stale after the commit).
- The lists group grants by type, searched over the type and the role title or full name, sorted by `type` or `role`/`user`, and paged. The user list takes `?type=`. The grants of every type on the page are read in one query.

### Error log (`error_log`)

- The files live in Django's `LOGGER_DIR_PATH`, read with the other settings (`platform::config::Settings::logger_dir`; unset or empty means no folder, so every file is missing). Only `error`, `request` and `root` (`<name>.log`) are served; any other name is "<name> Not Found".
- `error.log` is parsed from its last 8 MiB, once per file version (modified time and size), off the async threads. An entry starts with a `<asctime> ERROR EXCEPTION INFO:` line and ends at the next log record; a `<asctime> ERROR PATCHED : <id>` line hides that id's older entries. Entries are grouped by id, newest first, each field listing its distinct values, newest first.
- The value of any key whose name contains `password`, `otp`, `token`, `secret`, `code` or `key` (case-insensitive) is masked as `********` in every answer: the parsed entries, the graph, `view/` and downloads.
- A patch takes a 64-character hex id (lower-cased) and appends Django's `PATCHED` line, in UTC, to `error.log` and `root.log`.
- Downloads stream the file a line at a time; `view/` answers files up to 4 MiB, read as Python's text mode reads them.
- A clear empties the file and writes an `ERROR_LOG_CLEAR` audit row (`entity_name` `error_log`, `entity_id` `<name>.log`, the old and new size) in the same transaction.

### Task reports (`task_report`)

- The list is every report in id order (unpaged, as in Django), with the reporter's and the offender's full names; `?status=` keeps one status.
- A `PUT` looks the report up first ("Report not found"), then reads `status` (`PENDING`, `RESOLVED` or `REJECTED`, optional) and `updated_by` (checked, ignored). It sets the status, `updated_by` (the caller) and `updated_at`, and writes a `TASK_REPORT_STATUS` audit row with the old and new status, the offender as subject.

### Discord moderation (`discord`)

- `tasklist/` pages the karma activity log in id order, searched over the row id, the learner's name and the task's title and link. `status` is "Karma Awarded", "Peer Approved", "Appraiser Approved" or "Pending".
- `pendingcounts/` counts rows with `peer_approved = 0` and `appraiser_approved = 0` (`NULL` is not counted), overall or on the UTC day `?date=YYYY-MM-DD` names.
- `leaderboard/` counts approvals per approver for `?option=peer` (the default) or `appraiser`, most first, then by name and muid; anything else is "option must be 'peer' or 'appraiser'".

## Roles

- `capability.view`, `capability.grant` (grant and re-point) and `capability.revoke`, bundled as `capability.manage`: Admins, everywhere; the dropdowns need `capability.view`.
- `error_log.view` and `error_log.edit` (the `error_log.manage` bundle): Admins, Fellow and Tech Team. `error_log.clear`: Admins only.
- `task_report.view` and `task_report.edit` (the `task_report.manage` bundle): Admins and Fellow.
- `discord.moderate`: Admins and holders of the "Discord Moderation" capability.
- See [the permission matrix](../../roles/permission-matrix.md). Anyone else gets 403.

## Data

- Reads and writes `dynamic_role`, `dynamic_user` (through `platform::capability`), `task_report` and `system_action_log`. Reads `role`, `user`, `karma_activity_log` and `task_list`.
- Reads, appends to and truncates the log files; writes nothing else on disk.

## Differences from Django

| Bug | Change |
|---|---|
| W5-DYN-1 | No new grant (or re-point) names a role every learner holds; existing grants keep working |
| W5-DYN-2 | The dropdowns need `capability.view` |
| W5-DYN-3 | 16 method and path pairs answer 405 |
| W5-DYN-4 | A re-point of an unknown grant is a 400; its body is checked first |
| W5-DYN-5 | Grants are written under row locks in one transaction |
| W5-DYN-6 | The lists read the grants of a page in one query |
| W5-DYN-7 | Grants are listed by role title or full name, then id |
| W5-DYN-8 | Grant, re-point and revoke write audit rows |
| W5-DYN-9 | A create answers the role or user id |
| W5-ERR-1 | Secret values are masked in every answer |
| W5-ERR-2 | Record lines count only at the start of a line; an entry ends at the next record; fields are read in order; the patch id is 64 hex characters |
| W5-ERR-3 | Clearing is for Admins only and writes an audit row |
| W5-ERR-4 | Only `error`, `request` and `root` are served; `view/` refuses files over 4 MiB; parsing reads the last 8 MiB |
| W5-ERR-5 | 2 method and path pairs answer 405 |
| W5-ERR-6 | An `AUTH` or `BODY` that is not JSON is listed as text |
| W5-ERR-7 | The heatmap is keyed by the logged path; `last_incident` is the newest entry; both incident values are `null` for an empty log |
| W5-ERR-8 | The patch route answers with and without the trailing slash |
| W5-ERR-9 | A failed clear says "Could not clear the log file." and a failed patch write says "Could not write the log file." (Django has no such answers) |
| W5-TRP-1, W5-TRP-3 | 3 method and path pairs answer 405 |
| W5-TRP-2 | The list answers full names and DRF datetimes |
| W5-TRP-4 | A status is one of three values, and each change writes an audit row |
| W5-DMO-1 | `?date=` counts that UTC day; an unreadable date is a 400 |
| W5-DMO-2 | The task list is always in id order |
| W5-DMO-3 | The leaderboard ignores `search` |
| W5-DMO-4 | The leaderboard groups by approver account |

## Known gaps

- A-Q1: Rust's own errors are not written to `error.log`, so the viewer shows Django's errors only. This is left for the end-of-migration Sentry work.

## Tests

- `crates/admin` unit tests and doctests: the grant body checks and refusal placement, the list grouping and sort orders, the log parser (grouping, patches, forged lines, missing fields; proptests that any text parses), the masker (JSON walk and line scanner; proptests that no secret value survives and plain text is unchanged), the log tail read and parse cache, the view limits, a masked chunked download, the graph summary, the task report body checks and the Discord helpers.
- `crates/server/tests/api/admin/`: grant create, re-point and revoke on every path with audit rows, every create error, user grants opening and closing the Discord pages, access, the 405 pairs, both lists (search, sort, pages, `?type=`), task reports (list, status changes, audit rows, refusals, access), the Discord pages against SQL, and the error log over a temporary folder (list, patch, graph, files, masking, size cap, clear and its audit row, access).
