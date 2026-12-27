# Tasks (`crates/tasks`)

The tasks module owns the task catalogue: task types, the reference lists of the task form, staff task administration, the review queue, IG-lead submissions and the public task list. Wave 2 ports it in parts; this page lists what is served today.

| Part | Routes | Access | Status |
|---|---|---|---|
| Task types | `dashboard/task/list-task-type/` (GET, POST), `task-type/{id}/` (PUT, DELETE) | list: login; writes: `task.create_type`, `.edit_type`, `.delete_type` (Admins) | served |
| Reference lists | `dashboard/task/channel/`, `ig/`, `organization/`, `level/`, `task-types/`; `events/` | login; `events/`: `task.view_events` (Admins) | served |
| Staff tasks | `dashboard/task/` (GET, POST), `active/`, `inactive/`, `{id}/` (GET, PUT, DELETE) | `task.view`, `.create`, `.edit`, `.delete` (Admins, Fellow, Associate) | served |
| Review queue | `dashboard/task/pending/` (GET), `{id}/review/` (PATCH) | `task.review` (Admins: any task), cluster leads (IG-lead tasks of their cluster) | served |
| IG-lead submissions | `dashboard/ig/tasks/` (GET, POST), `{id}/` (GET, PUT, PATCH, DELETE), `{id}/history/` (GET) | IG leads of the task's group; history also `task.view_history` (Admins) and the cluster's leads | served |
| Public list | `dashboard/task/list/` (GET) | anyone; a login adds the caller's campus, IGs and `completed` | served |
| Event tasks | `dashboard/events/manage/{id}/tasks/` (GET, POST), `meta/` (GET), `{task_id}/` (GET, PATCH, DELETE) | the event's managers (`events::dash::manage`) | served (`event/`) |
| Event task feed | `dashboard/events/tasks/` (GET) | login | served (`event/feed.rs`) |
| Spreadsheets | `dashboard/task/csv/` (GET), `import/` (POST), `base-template/` (GET) | `task.export`, `task.import` | served (wave 4d, `sheets/`) |

## Behaviour

- **Task types.** The list is paged (`pageIndex`, `perPage`, `search` on the title, `sortBy` on title, the two users and the two dates). Without `sortBy` it is in id order. Each row gives the users' names. A create or edit takes `title` (required, at most 75 characters, trimmed). Titles are not unique, as in Django.
- **Spreadsheets.** `csv/` sends the active tasks as the staff list shows them (its search and `sortBy`, else id order) as the gzip-encoded `Task List.csv`, one column per Django serializer field; more than 10,000 matching tasks answer 400. `import/` takes an `.xlsx` in the multipart field `task_list` (or `file`), the twelve headers in row 1 and at most 5,000 rows holding data ("File not found.", "Empty csv file.", "<header> does not exist in the file.", "File has too many rows (max 5000)."). Each row is checked as the staff form checks a task, then its hashtag, title, channel, type, level, group, organisation and event; the valid rows become active tasks of the caller in one transaction, and the answer is `{Success, Failed}`, each failed row with its cells and `error`. `base-template/` is the import workbook, built in memory: the headers on `Sheet1` and the level, channel, type, group, organisation and event names on `Data Definitions`.
- **Error shapes.** They stay Django's: a create puts the field errors in `message.general`, an edit puts them in `response`, with an empty `general`.
- **Deleting a task type** is refused with 400 while a task (deleted ones included) or a company task template uses it: "This task type is in use (tasks: N) and cannot be deleted." The task type row is locked first, so a task cannot be created with it while the delete runs.
- **Reference lists** come in a fixed order: name or title, then id; levels by `level_order`, then id. `events/` is the constant list `["LearningFest", "Top100"]`.

- **Staff lists.** Live tasks only; `active/` and `inactive/` add the flag. `task_source` keeps one origin: `company` (the requester has a company), `ig_mentor` or `campus_mentor` (the requester holds an active grant of that scope on an approved application and an active mentor profile), `ig_lead` (see below) or `platform` (no requester). The company and mentor sources leave IG-lead tasks out. Search covers Django's 17 fields; `task/` is newest first. Each page reads its approved-karma counts and its skills in one query each.
- **IG-lead tasks** are marked only in the history: a create, update or resubmit row whose `new_data.submission_source` is `ig_lead`, on a task with an IG, no company and no event. `row.rs` holds this test as one SQL term, which every task route uses.
- **The staff form** follows `TaskModifySerializer`: a create needs `hashtag`, `title` and `type`; an edit is partial. Errors come back in `message`, by field, in the serializer's field order. A form body reads as DRF reads HTML input: an empty value is null where null is allowed, and a missing boolean is false on a create. `event_id` must be a live event the caller can see. Legacy `event` text that is an existing event's id moves to `event_id`.
- **Writes** run in one transaction with their history row in `system_action_log` (`TASK_CREATE` with `submission_source` `platform`, `TASK_UPDATE`, `TASK_DELETE`). Each row holds Django's snapshot of the task before and after. An edit answers the saved task in `message.general`. A delete is soft. When someone other than the requester deletes a task, the requester gets a notification ("Task Deleted"), written in the same transaction.
- **Reviewers** are Admins and cluster leads (`"{cluster} ClusterIGLead"`). Both count only through a verified, active, unrevoked role link. A cluster lead sees and reviews only IG-lead tasks of interest groups in their cluster.
- **The queue** shows live tasks, `pending` ones unless `approval_status` says otherwise (empty means any). `source` (or its alias `role`) keeps one origin: `mentor`, `company`, `ig_lead` or `admin` (no requester). Other filters: `ig_id`, `cluster`, `level_id`, `type_id`, `requested_by`, and for Admins `company_name` and `mentor_name`. The answer is `{tasks, pagination}`, oldest first.
- **A review** (`action`: `approve`, `reject` or `request_changes`) runs Django's checks in its order. Refusals carry `message.error_code` where Django set one (`INVALID_ACTION`, `REASON_REQUIRED`, `TASK_NOT_FOUND`, `INVALID_STATUS_TRANSITION`, `TASK_MODIFIED`). Admins may set `usage_count`, `variable_karma`, `bonus_karma` and `bonus_time` when they approve. Nobody reviews a task they created or requested. A rejection or change request needs a reason. The review writes one `TASK_REVIEW` history row and notifies the requester, unless the requester is the reviewer. For IG-lead tasks the notification links to the task.
- **IG leads** (`"{code} IGLead"`, verified, active, unrevoked) submit tasks for the groups they lead. The form follows `_BaseIGTaskWriteSerializer`: `hashtag`, `title`, `karma`, `type` and `ig` are required on a create or `PUT`; a `PATCH` is partial. The group must be active, and the skills active ("Invalid or inactive skill IDs: …"). Admin-only and server-managed fields are refused by name ("This field cannot be set by IG Leads."). A form body is read as Django normalises it: last values, and `skill_ids` as a repeated key or one JSON string.
- **A submission** is inactive and pending (`usage_count` 1, no variable or bonus karma) and records `TASK_CREATE` with `submission_source` `ig_lead`. An edit sends the task back to pending, clears the review and records `TASK_UPDATE`, or `TASK_RESUBMIT` after a rejection or change request. Approved tasks cannot be edited or deleted; a delete is soft. Creates and edits notify the cluster's leads, or the Admins when the cluster has none, with a "Review" button to the verification page.
- **The IG list** shows the lead's groups' IG-lead tasks, newest first, with filters on group, status, cluster, level, type, channel, author and `active`. **The history** lists a task's rows newest first, deleted tasks included, filtered by action, actor and dates (a date covers its whole UTC day).
- **Times.** Where Django took the clock from `get_current_utc_time`, Rust cuts it to the whole second with `platform::time::whole_second`: `deleted_at` of both deletes, a submission's `requested_at` and the review's `updated_at` check. `created_at` and `updated_at` keep the fraction, which MySQL rounds, as Django's `auto_now` did. An IG create answers the stored row, as Django re-read it.
- **Event tasks** (`event/`, wave 4) are `task_list` rows with an `event_id`, written through this crate's form rules (hashtag clash, protected hashtags, karma at least 1). A manager's new task is pending and inactive until an Admin reviews it; an edit of the karma, type or IG of an approved task sends it back to pending (B-Q5). Delete is soft and refused while karma logs name the task. Each write has a `TASK_CREATE`, `TASK_UPDATE` or `TASK_DELETE` history row. `meta/` lists the task types, IGs, levels, channels and organisations, ordered by name or title. The feed lists the live, reviewed tasks of the published or ongoing events the caller may see, with the public list's campus rule and `completed`.
- **The public list** answers `{start_journey, become_expert, events}`, unpaged. `start_journey` holds tasks with no IG and no event, minus interns' tasks; `become_expert` company tasks and the caller's IG tasks (or the previewed `ig_id`); `events` tasks of live events the caller may see. Each section is ordered by level (events by event title), then title. `completed` reads the caller's approved karma for the listed tasks only.

## Karma awards (`karma.rs`)

Every producer that awards or takes back karma calls one helper (Django `utils/karma.py:62-169`, `add_karma` and `remove_karma`): circle meetings, events, projects, social links, and later mentors and interns.

```rust
let grant = tasks::karma::Grant::new("#lcmeetattendance", approver).about(&meeting_id); // .karma(n) overrides the task's
let given = tasks::karma::award(&mut tx, Some(&mut outbox), &grant, &user_ids).await?;
let taken = tasks::karma::remove(&mut tx, Some(&mut outbox), &grant, &user_ids).await?;
```

- **The task** is the one with the hashtag, lowest id first. An award needs it live (not deleted); a removal takes back karma of a deleted task too. No task: nothing happens.
- **The accounts.** The users' rows are locked in id order. If a user or the approver is not an active account, nothing happens, as in Django.
- **An award** writes one `karma_activity_log` row per user: the grant's karma (0 or none keeps the task's), the entity in `task_message_id`, peer and appraiser approved by the approver, `mentor_review_status` `PENDING`, created by the user. Each wallet gets `karma = karma + n` and `karma_last_updated_at`; a missing wallet is created first. A user who already holds the award for that task and entity is skipped.
- **A removal** deletes the users' rows of that task and entity and subtracts exactly their karma from each wallet.
- **Notifications.** With an outbox, each user gets `KARMA_AWARDED` or `KARMA_REMOVED` ("You earned 7 karma for {task title}."), keyed by the log row. The approver is named as actor only when the karma is someone else's.
- Both run in the caller's transaction: a rollback leaves no row, no wallet change and no notification.

## Changes from Django

| Number | Change |
|---|---|
| W2-TSK-1 | The six method and path pairs that Django routed but answered with 500 now answer 405. |
| W2-TSK-2 | A task type in use cannot be deleted. Django deleted every task of that type, with its karma history, and left wallets unchanged. |
| W2-TSK-4 | Hashtags are stripped and unique among all tasks, deleted ones included ("A task with this hashtag already exists." / "This hashtag was used by a deleted task."). Django checked them on the IG path only. The unique key from db-scripts alter 1.99 turns a race into the same 400. |
| W2-TSK-5 | `active=true` on an edit needs an approved task. Django refused it only for IG-lead tasks, so a pending company or mentor task could go live without review. Django's text is kept for IG-lead tasks; other tasks get "Pending or unapproved tasks cannot be activated outside verification." |
| W2-TSK-6 | System tasks (the LC meeting, intern, introduction and flagging hashtags, and `#social_*`) keep their hashtag and cannot be deleted. |
| W2-TSK-8 | `expected_updated_at` stays optional and is compared to the second, as `updated_at` is stored; a mismatch is 409 with `statusCode` 409. |
| W2-TSK-9 | An approval re-checks the task: its interest group must be active and its hashtag still free (400). Django approved it as it stood. |
| W2-TSK-10 | Reviewer notifications link to the verification page (`/dashboard/management/tasks/task-verification`); Django linked a page that does not exist. "IG Task Resubmitted" is used only when the task came back from a rejection or a change request; Django said it on every edit. |
| W2-TSK-11 | The public list applies the campus rule to all three sections. Django applied it to `start_journey` only, so campus-only IG and event tasks were listed to anyone. |
| W2-TSK-12 | The public list refuses a bad token (403, `statusCode` 1000), as Django's `OptionalAuthentication` did; no token is anonymous. |
| W2-TSK-13 | `created_by` is never read from the body. |
| W2-TSK-14 | karma is null or at least 1, `usage_count` at least 1, `bonus_karma` at least 0. |
| W2-TSK-15 | A form body's `skill_ids` (a repeated key or one JSON string) is read. Django dropped it. |
| W2-TSK-18 | Writes lock the task row alone. Django also locked the joined IG and user rows. |
| W2-TSK-19 | The review queue checks `approval_status` (400 on an unknown value) and orders by creation time, then id. The `mentor` and `company` sources need a verified, active role link; Django took any link. |
| W2-TSK-20 | The reference lists have a fixed order. |
| W2-TSK-25 | Skill links are written for the row's id, not the id as typed in the URL. |
| W2-TSK-22 | Role titles match exactly. Django matched IG-lead codes case-insensitively in some checks and exactly in others. |
| W2-TSK-23 | A revoked role link never makes a reviewer. Django's Admin check read the token's roles and ignored `revoked_at`. |
| W2-TSK-26 | `discord_link` must be `http` or `https`. |
| W2-TSK-29 | A requester's company is read as one row, the first by id: the `company` table has no unique key on its user, and Django's join listed a task once per company row in the review queue and the public list. |
| W2-TSK-30 | A task form takes at most 100 skill ids (DRF's "Ensure this field has no more than 100 elements."); repeats are dropped in one pass. Django took any number, and a long list overran MySQL's limit on bound values (500). |
| W2-TSK-31 | The task CSV is in id order without `sortBy`; Django's had no order. |
| W2-TSK-32 | An import checks each row's fields as the staff form does, and a bad row fails alone with `"<field>: <message>"`; failed rows keep every cell; hashtags compare as MySQL compares them. Django checked the fields for the whole batch, so one bad cell created no task. |
| W2-TSK-33 | The import template is built in memory. Django opened it from the working directory and answered 500 when the server started elsewhere. Its reference columns are in id order (levels by level order); Django's had no order. |
| W2-TSK-34 | An upload that is not a readable .xlsx answers 400 "The file is not a readable .xlsx workbook."; Django answered 500. |
| W4-LC-10 | Karma changes are column updates (`karma = karma ± n`) in the action's transaction, under the users' row locks; a missing wallet is created. A removal takes back the rows of its entity and exactly their karma; Django took the user's newest log of the task and subtracted the karma it was asked to. |
| W4-LC-16 | Addressed together with the circle routes (number only). |
| Q10 | The task-type list and the five reference lists are open to any logged-in user. Django allowed staff, Company, Mentor and IG or cluster leads. The rule table never grants access on a data role, and these lists are public reference data. |

## Tests

- Unit tests: `karma.rs` (the grant, who is named as actor), `access.rs` (role matching), `types.rs` (title rules, the "in use" text), `row.rs`, `snapshot.rs` (Django's keys and formats), `rules.rs` and `skills.rs` (doctests), `staff/form.rs` (HTML input rules, bounds), `staff/write.rs`, `changes.rs`, `notice.rs`, `review/queue.rs` (filters), `review/input.rs` (Django's override and reason rules) `review/act.rs` (the checks' order, the written columns, the texts), `fields.rs`, `ig/*` (body normalising, locked fields, the views' filters, dates) and `public.rs` (the sections' filters).
- API tests: `crates/server/tests/api/tasks_admin/`; `sheets.rs` covers the CSV, the import's limits and row errors and the template; `karma.rs` covers awards, repeats, removals, wallet totals, the notifications, inactive accounts, deleted tasks and the rollback. `one_connection.rs` runs the app on a pool of one connection: the staff form's event check reads on the write's own connection, and the history page lets its connection go before the page is read.
- Parity: `tools/paritylib/wave2/tasks.py` (fixtures and about 70 requests over every route) and `rules_tasks.py` (the rules for Q10, W2-TSK-2, -10, -19, -20 and write times).
