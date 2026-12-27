# Media content: the four shows (`crates/media_content`)

Media content is the schedule of μLearn's four recurring shows: Office Hours sessions, Salt Mango Tree and Inspiration Station episodes, and Grab Your Superpowers sessions. All four share the `media_content` table, told apart by `content_type`. Anyone may read them; five staff roles write them, one at a time or from a CSV file. A new record can be announced to every user (the three campus shows) or to the learners of its interest groups (Office Hours). The crate ports `api/dashboard/media_content/`.

## Routes

Every path is under `/api/v1/dashboard/media-content/`. `<show>` is `office-hours`, `salt-mango-tree`, `inspiration-station` or `grab-your-superpowers`.

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `<show>/` | anyone (public) | `*ListCreateAPI.get` | `{data: [Record], pagination}` |
| POST | `<show>/` | `media_content.create` | `*ListCreateAPI.post` | "<show> created successfully." and the record |
| GET | `<show>/{id}/` | anyone (public) | `*DetailAPI.get` | "<show> retrieved." and the record |
| PATCH | `<show>/{id}/` | `media_content.edit` | `*DetailAPI.patch` | "<show> updated." and the record |
| DELETE | `<show>/{id}/` | `media_content.delete` | `*DetailAPI.delete` | "<show> deleted." |
| POST | `bulk/import/` | `media_content.import` | `MediaContentBulkImportAPI.post` | "Bulk import completed." and the counts |
| GET | `bulk/export/{content_type}/` | `media_content.export` | `MediaContentBulkExportAPI.get` | `{content_type}_export.csv`, gzip |

`<show>` in a message is its label: "Office Hours session", "Salt Mango Tree episode", "Inspiration Station episode" or "Grab Your Superpowers session". Other methods answer 405.

## Behaviour

### Reads

- A list holds the show's records that are not deleted, newest date first, then newest made, then by id (W4-MED-9). `?status=upcoming|ongoing|completed` (repeated or comma separated) compares the record's date with today's UTC date; `?zone=` narrows the two episode shows; `?search=` and `?sortBy=` work as in every list. A page costs three queries, whatever its size.
- Reads never look at a token: a bad token reads like no token (`PublicGetMixin`).
- Office Hours list their interest group names (one query per page) and the poster as a URL.

### Writes

- The body is JSON or a form (Office Hours also take a multipart poster upload). Unknown fields are refused with "Unknown field."; field errors come under `message` with the general "Invalid data.". Required: the title (`topic` for the two episode shows), the date and the time, and the campus for the three campus shows. Office Hours dates are `DD/MM/YYYY`, the others `YYYY-MM-DD`; times are `hh:mm` or `hh:mm:ss`.
- Office Hours carry interest group ids. Repeated ids count once, unknown ids are listed in the error, and the record, its link rows and its stored list of link ids are written in one transaction (W4-MED-4). An edit that sends `interest_groups` replaces the links; one that does not keeps them.
- Every create, edit, delete and imported record writes an audit row (`MEDIA_CONTENT_CREATE`, `_UPDATE`, `_DELETE`, `_IMPORT`) in the same transaction (W4-MED-10).
- A delete is soft: the record leaves every read and keeps its poster file.

### Posters (Office Hours)

- An upload is checked from its bytes (5 MB at most, an image) and stored under a name the server picks, `media_content/posters/<uuid>.<ext>`, before the transaction; it is kept after the commit or removed. The file an edit replaces or clears is deleted after the commit (W4-MED-6).
- A text value may clear the poster (null or blank), resend the record's own poster (its key or this server's URL of it), or name an outside `http(s)` image. Anything else is refused with the reason.
- An outside image is handed to the poster worker after the commit (`mu_celery.media_content_tasks.fetch_and_attach_poster`, arguments `[id, url, "posters", "poster_thumbnail"]`, and on an edit the old poster's key or null). The stored poster stays until the worker replaces it (W4-MED-5). The download itself stays in the Python worker.

### Announcements

- Whether a new record is announced is decided before anything is written, from where the caller holds `media_content.announce`. The three campus shows go to every user (one broadcast) only from a caller who holds it everywhere: verified Admins and holders of the Push Notifications capability. An Office Hours session goes to the learners of its interest groups when the caller holds it everywhere or is the `{code} IGLead` of every tagged group; a learner in several of them hears once.
- A record that is not announced is still made, and the answer adds "It was not announced to all users: that needs the Push Notifications permission.". An Office Hours session tagged with no group has nobody to tell and gets no note.
- The notifications are written in the record's transaction, keyed `<TYPE>:<id>:1`; pushes follow the push settings (the four types are off by default).

### Import and export

- The import takes one CSV file (`text/csv`, `application/csv` or `application/vnd.ms-excel`, UTF-8, at most 200 rows). Each row names its `content_type`; it is checked by that show's rules and reported by line number, title and reason when it fails. A short row reads its missing cells as empty (W4-MED-7); a `file` field that is not a file is "File is required.".
- Office Hours rows name their interest groups, matched without regard to case or accents, all of the file's in one query (W4-MED-8). A poster cell must be an outside image for the worker.
- The rows that pass are written in one transaction with their links, one audit row each, and their announcements in one batch. `announcements_skipped` counts every imported record the announce rule left unannounced.
- The export streams one show's records in the list order, 500 rows per query, with Django's columns; Office Hours list their group names as Python did (`['A', 'B']`).

## Roles

The write actions (`media_content.create`, `.edit`, `.delete`, `.import`, `.export`; the editor's `media_content.write` bundle) are Django's five roles on every show and record: Admins, Associate, IG Lead, Zonal Campus Lead and District Campus Lead. `media_content.announce` is Admins and the Push Notifications capability everywhere, and `{code} IGLead` for that group. Writes check the token first (403 with `statusCode: 1000` without one), then the role (403 "You do not have the required role to access this page."), then the body. The full matrix is in [roles/permission-matrix.md](../../roles/permission-matrix.md).

## Data

Reads and writes `media_content` and `ig_media_content_link`; reads `interest_group`, `user_ig_link` and the role and capability tables; writes `notification` or `broadcast_notification` and `system_action_log`; poster files under `media_content/posters/`.

## Differences from Django

| Bug | Change |
|---|---|
| W4-MED-1 | Fixed (details in the confidential notes) |
| W4-MED-2 | Fixed (details in the confidential notes) |
| W4-MED-3 | Left to the Python worker, which downloads the poster (details in the confidential notes) |
| W4-MED-4 | Office Hours writes are one transaction with their links; repeated interest group ids count once |
| W4-MED-5 | A poster URL keeps the stored poster until the worker replaces it |
| W4-MED-6 | Uploads are checked before anything is stored, and a replaced or cleared poster's file is deleted after the commit |
| W4-MED-7 | A short CSV row and a `file` field that is not a file are refused with a message, not a 500 |
| W4-MED-8 | CSV interest group names match without regard to case or accents; the lowest id wins a tie |
| W4-MED-9 | Lists and exports end their order with `id`; the export streams in pages (the CSV formula guard stays deferred) |
| W4-MED-10 | Every write leaves an audit row; the five roles keep writing every record |
| W4-MED-11 | Dates and times take ASCII digits only (Python's `strptime` also took other Unicode digits) |
| W4-MED-12 | `link` takes `http(s)` URLs only (DRF's `URLField` also took `ftp`) |

Other small changes: a poster upload's type is read from its bytes, so Django's extension message is not given; an Office Hours session with no group is not announced and gets no note; `status` uses the UTC date.

## Tests

- `crates/media_content` unit tests and doctests: the date and time parsers and the CSV reader (with proptests), the field rules, the poster decision, the announce rule and its notices, row rendering, the export's page condition.
- `crates/server/tests/api/media_content/`:
  - `reads.rs`: public lists with order, status, zone, search, sort and pages, a token ignored, ties by id, one record per show, deleted records gone, 405s;
  - `access.rs`: anonymous, bad token, a stranger and each of the five roles on every write, the import and the export;
  - `writes.rs`: every show's create, edit and delete with their audit rows, DRF field errors, interest group links kept once and replaced in one write;
  - `announce.rs`: broadcasts from Admins and the Push Notifications capability only, Office Hours from a lead of every tagged group to each learner once, the push task;
  - `posters.rs`: uploads under server names, replace and clear deleting files, a soft delete keeping them, refused text, the worker task's arguments with the poster unchanged;
  - `bulk.rs`: an import's good and failed rows, names matched without case, the caps and bad files, an Admin import announcing every record; the export's columns, order and gzip.
- Every test makes its own accounts and rows (marked `w4m…`) and removes them.
