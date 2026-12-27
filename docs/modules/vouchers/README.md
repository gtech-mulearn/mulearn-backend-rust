# Karma vouchers (`crates/vouchers`)

A karma voucher is a claim ticket: staff issue it to a learner for a task, month and week, the learner gets it by mail, and the Discord bot pays the karma when the learner posts the code. No route here awards karma. The crate ports `api/dashboard/karma_voucher/` (wave 5).

## Routes

Every path is under `/api/v1/dashboard/karma-voucher/`. Each route needs one `voucher.*` action; the editor's `voucher.manage` bundle ticks them all.

| Method | Path | Permission | Django view | Answer |
|---|---|---|---|---|
| GET | `''`, `create/` | `voucher.view` | `VoucherLogAPI.get` | `{data: [Voucher], pagination}` |
| POST | `''`, `create/` | `voucher.create` | `VoucherLogAPI.post` | "Voucher created successfully" and the voucher |
| PATCH | `update/{id}/`, `delete/{id}/` | `voucher.edit` | `VoucherLogAPI.patch` | "Voucher updated successfully" and the voucher |
| DELETE | `update/{id}/`, `delete/{id}/` | `voucher.delete` | `VoucherLogAPI.delete` | "Voucher successfully deleted" |
| POST | `import/` | `voucher.import` | `ImportVoucherLogAPI` | `{Success: [Voucher], Failed: [row]}` |
| GET | `export/` | `voucher.export` | `ExportVoucherLogAPI` | `Voucher Log.csv`, gzip |
| GET | `base-template/` | `voucher.import` | `VoucherBaseTemplateAPI` | `voucher_base_template.xlsx` |

Django's eight pairs that always answered 500 (PATCH and DELETE on `''` and `create/`, GET and POST on `update/{id}/` and `delete/{id}/`) answer 405, as does every other method (W5-KV-16).

## Behaviour

### Reads

- The list is `voucher_log` joined to the holder, the task and the two staff accounts, one page in one query plus the count. `?search=` covers the holder's and both staff names, the task title, karma, month, week, claimed, description, event and code; `?sortBy=` takes Django's twelve keys; without one the list is in id order.
- The export streams every voucher with the list's columns, a page at a time in `created_at, id` order; the header is written even with no voucher, `claimed` is `True`/`False` (W5-KV-12; the CSV formula guard stays deferred).
- The template has "Sheet1" with the seven import headers (`muid`, `karma`, `hashtag`, `month`, `week`, `description`, `event`) as its first and active sheet, and "Data Definitions" with the live task hashtags (sorted), months and weeks (W5-KV-3, W5-KV-6).

### Writes

- Create takes `user` (muid or email), `task`, `karma`, `month`, `week`; edit takes `new_user`, `hashtag`, `new_karma`, `new_month`, `new_week`, all optional. Unknown fields are refused. Karma is 1 to 2,147,483,647 ("Enter a valid karma"), a holder is never the caller ("You cannot issue a voucher to yourself."), and a holder has one voucher a year per task, month and week (W5-KV-1).
- A holder named by muid matches as SQL compares; one named by email must equal the account's email after lowercasing; no match or more than one is "Enter a valid user". Only active accounts hold vouchers. A deleted task is "Enter a valid task"; an inactive one is allowed (W5-KV-9, W5-KV-11).
- Codes are `P<ddmmyy><serial>` (UTC date), allocated under one MySQL lock from the day's highest code, counting the codes audit rows name, so a deleted voucher's code is never issued again; `voucher_log.code` is unique (W5-KV-2, alter 2.08).
- An edit or delete works only on an unclaimed voucher, read again and locked in its transaction: a claim the bot records meanwhile is never undone, and a claimed voucher is "Voucher Not available" or "Cannot delete a voucher that has already been claimed." (W5-KV-10).
- Every create, edit, delete and imported voucher writes an audit row in its transaction (`VOUCHER_CREATE`, `_UPDATE`, `_DELETE`, `_IMPORT`), naming the voucher by its code (W5-KV-1).

### Import

- One `.xlsx` file in the multipart field `voucher_log`, at most 5 MiB and 1,000 data rows; the first sheet is read under the seven headers within the shared cell caps. A missing file is "File not found.", a file that is no workbook "Invalid file.", an empty sheet "Empty csv file.", a missing header "<header> does not exist in the file." (W5-KV-6, W5-KV-7).
- Rows are checked one by one against one users query and one tasks query, muids and hashtags casefolded: holder (never the caller), live task, karma, month, week when given, description and event within 50 characters, not a repeat of an earlier row ("Duplicate row in the file."). Valid rows are issued in one transaction under the code lock; a row repeating this year's voucher fails alone (W5-KV-5, W5-KV-9).
- The answer is 200 whenever the file is readable. Failed rows carry the seven columns as text or null plus `error`, in file order (W5-KV-8). `message.general` is a flat list (W5-KV-14).

### Mail

- Django drew the card and sent it by SMTP in the request. No `mu_celery` task can carry it, so each voucher's mail is a job for the wave 5 Rust worker, queued after the commit on the `mulearn-rs` list: `mulearn_rs.vouchers.send_voucher_mail`, arguments `[voucher_id, kind]`, `kind` one of `create`, `import`, `update` (W5-KV-4). The worker reads the voucher when it runs, skips one deleted or claimed since, and draws "July" alone when the week is empty (W5-KV-13).
- An edit that changes the holder, task, karma, month or week queues the mail again for the current holder (W5-KV-17).

## API description

Every route is in the OpenAPI description ([docs/api/](../../api/README.md)): `#[utoipa::path]` on each handler, the request and import schemas in `crates/vouchers/src/openapi.rs`, and `rows::Voucher`, the typed answer every route serializes. The API tests check each answer against it.

## Roles

Every `voucher.*` action is Admins, Fellow and Associate, everywhere; `voucher.import` also guards `base-template/` (W5-KV-3). The check order is token (403 with `statusCode: 1000`), role (403), then the body.

## Data

Reads and writes `voucher_log` and `system_action_log`; reads `user`, `task_list` and the role tables. The import never writes `mail` (dropped by alter 2.08, W5-KV-15).

## Differences from Django

| Bug | Change |
|---|---|
| W5-KV-1 | Karma 1 to 2,147,483,647 on every path, no self-issue, an audit row per write |
| W5-KV-2 | Codes allocated under a lock from the day's highest code, never reused; `UNIQUE(code)` |
| W5-KV-3 | `voucher.import` only; live tasks only |
| W5-KV-4 | Import capped, written in batches, mails queued after the commit |
| W5-KV-5 | Per-row outcome; in-file duplicates refused ("Duplicate row in the file.") |
| W5-KV-6 | The template opens on Sheet1, and the import reads the first sheet |
| W5-KV-7 | Byte, cell and row caps; 400 "Invalid file." for a non-workbook |
| W5-KV-8 | Failed rows carry the seven columns as text or null, plus `error` |
| W5-KV-9 | Import: casefolded maps; create and edit: muid as SQL compares, email exact after lowercasing, two matches refused |
| W5-KV-10 | Edits and deletes only on a voucher still unclaimed in their transaction |
| W5-KV-11 | Deleted tasks refused; inactive tasks allowed |
| W5-KV-12 | Export joined, streamed, ordered by `created_at, id` (formula guard deferred) |
| W5-KV-13 | The card shows the month alone when the week is empty (worker) |
| W5-KV-14 | `message.general` is a flat list |
| W5-KV-15 | No `mail` column is written (alter 2.08 drops it and adds `UNIQUE(code)`) |
| W5-KV-16 | The eight always-500 method and path pairs answer 405 |
| W5-KV-17 | An edit that changes what the card shows mails the current holder again |

Other small changes: audit rows name a voucher by its code; `description` and `event` are held to the column's 50 characters on every path.

## Tests

Unit tests and doctests in `crates/vouchers`; API tests in `crates/server/tests/api/vouchers/` (access and 405s, list, export, template, create, edit, delete, import outcomes and refusals, audit rows, worker jobs). Hand mutants: `/mnt/storage/mulearn-rs/mutants/w5_vouchers.py`.
