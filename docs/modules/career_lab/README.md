# Career lab (`crates/career_lab`)

The career lab is the staff side of the hiring posts. It ports `api/dashboard/career_lab/career_lab_views.py` and its serializer. The public lists of the same posts, `career-lab/ongoing/` and `career-lab/previous/`, are served by `site::careers` (see [site/](../site/README.md)). This crate reads its rows through `site::careers`, so both sides write a post the same way.

It is its own crate because it shares nothing with `companies`: it is another Django app, it uses only the `hiring` table, and Admins and Associates use it, not companies.

## Routes

Every path is under `/api/v1/dashboard/career-lab/`. 7 operations. Every other method on these paths answers 405 in the envelope.

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `hiring/` | `career_lab.view` | `HiringAPI.get` | `{data, pagination}` |
| POST | `hiring/` | `career_lab.create` | `HiringAPI.post` | the post |
| GET | `hiring/{hiring_id}/` | `career_lab.view` | `HiringDetailAPI.get` | the post |
| PUT | `hiring/{hiring_id}/` | `career_lab.edit` | `HiringDetailAPI.put` | the post |
| DELETE | `hiring/{hiring_id}/` | `career_lab.delete` | `HiringDetailAPI.delete` | message |
| GET | `hiring/csv/` | `career_lab.export` | `HiringCSVAPI.get` | a gzipped CSV file |
| POST | `hiring/csv/` | `career_lab.import` | `HiringCSVAPI.post` | `{created, errors}` |

`hiring/csv/` is registered so it wins over `hiring/{hiring_id}/`.

## Behaviour

- A post is `HiringSerializer`'s fields in order: `id`, `posted_date`, `role`, `organization`, `title`, `location`, `lastdate`, `applylink`, `jdlink`, `duration`, `remuneration`, `vacancies`, `extracontent`, `created_by` and `updated_by` (full names, left out when unset), `created_at` and `updated_at`.
- `role`, `organization` and `lastdate` are required on a create. Texts are trimmed and keep their column lengths. `vacancies` is null or 0 to 4294967295. `PUT` is partial, as Django's was, and answers 404 for an unknown post before it checks the fields.
- `applylink` and `jdlink` hold at most 200 characters and must be `http(s)` links (W4-CAR-4). Each failed check is listed.
- The list takes the public filters (`status`, `organization`, `role`, `location`, `duration`, `title`, `min_vacancies`, `max_vacancies`), `search` over role, organization, title and location, and `sortBy`.
- The export streams every matching post in id order, with a fixed header of the 17 fields (W4-CAR-1). It takes the list's filters but not `search`.
- An import reads the multipart field `file`, UTF-8 with or without a byte order mark. It ignores the system columns of an export (`id`, `created_by`, `created_at`, `updated_by`, `updated_at`), so an export imports again. An empty cell is null. A file holds at most 2 MiB and 2000 rows. Every row is checked as a create, then the valid rows go in together in one transaction. The answer counts the posts made and lists each refused row's number (the header is row 1) and its errors (owner ruling Q8, W4-CAR-3).
- A CSV record ends at a line break, as Python's `csv` module reads it; a lone `\r` also ends one.

## Roles

- Every `career_lab.*` action (`view`, `create`, `edit`, `delete`, `import`, `export`; the editor's `career_lab.manage` bundle) is Django's `@role_required([ADMIN, ASSOCIATE])`: the Admins and Associate roles, everywhere (see [the permission matrix](../../roles/permission-matrix.md)). Anyone else gets 403.

## Data

- Reads and writes `hiring`. Reads `user` for the names.
- Writes no audit row and no notification, as in Django.

## Differences from Django

| Bug | Change |
|---|---|
| W4-CAR-1 | One query a page instead of two per row; the export is streamed with a fixed header |
| W4-CAR-2 | Deferred (details in the confidential notes) |
| W4-CAR-3 | Imports are limited to 2 MiB and 2000 rows, checked first and written in one transaction |
| W4-CAR-4 | `applylink` and `jdlink` must be `http(s)` links |

## Tests

- `crates/career_lab` unit tests and doctests: the form checks and field order, the CSV reader (with a proptest round trip through `platform::csv_export::line`), the import's row bodies, sorting and limits, and the export cells.
- `crates/server/tests/api/companies/career_lab.rs`: access by role, create, read, edit and delete, the list filters, the gzipped export, and imports with row errors, a byte order mark, the 2000-row and 2 MiB limits, a missing field and a file that is not UTF-8.
