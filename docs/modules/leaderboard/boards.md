# Student and college boards (`boards.rs`, `snapshot.rs`, `repo.rs`, `haystack.rs`)

Four boards, each in a default (top 20) form and a paged and searched form. All four are read from the in-memory snapshot ([snapshot-and-rank.md](snapshot-and-rank.md)).

## Routes

| Method | Path | Who may call |
|---|---|---|
| GET | `leaderboard/students/` | public |
| GET | `leaderboard/students-monthly/` | public |
| GET | `leaderboard/college/` | public |
| GET | `leaderboard/college-monthly/` | public |

Optional query parameters: `pageIndex`, `perPage`, `search`.

## Behaviour

Each request (`lib.rs:103-141`):
1. Takes the current snapshot from `Boards::get()`. No SQL runs. Right after the process starts, until the first build ends, the request waits for it. The wait ends with a 500 after 60 s, or earlier with a 504 when the request deadline passes (`MULEARN_RS_REQUEST_TIMEOUT_SECS`, 30 s by default).
2. Parses `pageIndex`, `perPage` and `search` with `PageQuery::parse`. The last value of each parameter wins, as with Django's `QueryDict.get`.
3. If none of the three is present, it returns the board's prepared top-20 body: bytes serialized when the snapshot was built (`TopBodies`, `boards.rs:143`). These rows have no `rank`.
4. Otherwise it searches the board (every row when `search` is absent or empty), cuts the requested page and returns `{data, pagination}`. Each row has `rank`: its position on the whole board.

| Board | Rows | `total_karma` | Count field |
|---|---|---|---|
| `students/` | every eligible student | wallet karma, 0 without a wallet | none |
| `students-monthly/` | eligible students whose month total is above 0 | approved and intern karma this UTC month | none |
| `college/` | every organization with `org_type = 'College'` | `organization.cached_total_karma` | `total_students` = `organization.cached_member_count` |
| `college-monthly/` | Colleges with at least one member who has a counted log this month | approved and intern karma of the members this month | `students` = members with a counted log |

The two `cached_*` columns are read as stored. This module does not compute them.

## Who is on the student boards

A user is eligible (`repo.rs:39`) when all of these hold:
- not suspended: `user.suspended_at` and `user.suspended_by` are both NULL;
- in the Discord guild: `user.exist_in_guild = 1`;
- has a `user_role_link` to the role titled `Student`;
- has a `user_organization_link` to an organization with `org_type = 'College'`.

Role and organization links count whatever their state (verified or not). This is Django's `eligible_students` (`api/leaderboard/boards.py:15`). Django left out suspended users through `User.objects` (`db/user.py:36`); Rust filters them in the SQL.

- `students/` lists every eligible student. One with no wallet row has `total_karma: 0` and comes last.
- `students-monthly/` lists eligible students whose month total is above 0.

## Order and ties

| Board | Order (`repo.rs`) |
|---|---|
| `students/` | `wallet.karma` desc, then `wallet.updated_at` desc (most recently changed first), then `wallet.created_at` asc, then `user.id` asc. Students without a wallet come last, by `user.id`. |
| `students-monthly/` | month total desc, then `user.id` asc |
| `college/` | `cached_total_karma` desc, then `organization.id` asc |
| `college-monthly/` | month total desc, then `organization.id` asc |

Every order ends on a unique id, so within one snapshot a row always has the same rank. MySQL does the sorting, so the id tie-break uses the column collation, as Django's ORM did. The snapshot keeps the rows in that order; rank is the row index + 1.

## The monthly window

- The window is the current UTC month, half-open: `[first day 00:00, first day of next month 00:00)` on `created_at` (`platform::time::month_range`). It is fixed when the snapshot is built. The snapshot records it as `month` (`YYYY-MM`).
- **Monthly student board** ([ADR 0011](../../adr/0011-monthly-board-counts-approved-karma.md)): per user, the sum of `karma_activity_log.karma` where `appraiser_approved = 1`, plus every `intern_karma_activity_log.karma`, inside the window (`repo.rs:62`). A log with `appraiser_approved` 0 or NULL does not count. Only totals above 0 are listed.
- **Monthly college board** (`repo.rs:99`): the same per-user sums (approved plus intern), added up over each College's distinct members. A member with two link rows to one College counts once; a member of two Colleges counts in both. `students` is the number of members with at least one counted log. The member's roles, guild membership and suspension are not checked, as in Django. A College whose total is 0 or less is still listed.

When a new UTC month starts, the first request that receives a snapshot from the old month wakes the refresher at once (`refresh.rs:47-49`). Requests keep getting the old month's boards until that build finishes.

## Paging

The rules are shared with every paged route ([pagination-and-search.md](../platform/pagination-and-search.md)):
- the paged form is used when `pageIndex`, `perPage` or `search` is present, even with an empty value;
- `perPage` defaults to 10 and is clamped to 1–1000;
- `pageIndex` is read like Python `int()`; a value below 1, or one that is not a number, means page 1;
- a page past the end returns the last page; there is always at least one page;
- `rank` is the position on the whole board, before search. Page 2 with `perPage=20` starts at rank 21.

A page is a slice of the hit list. Only the rows of that page are turned into JSON.

## Search

| Board | Fields searched |
|---|---|
| `students/`, `students-monthly/` | `full_name`, `muid` |
| `college/`, `college-monthly/` | `title`, `code` |

- A row matches when one of its fields contains the search text. Both sides are folded with `platform::search::fold` first: NFKD, accents dropped, lowercase, `ß` → `ss`. This approximates MySQL's `utf8mb4_0900_ai_ci` collation. "jose" finds "José" and "MULLER" finds "Müller". All four boards use this one rule.
- `haystack.rs` folds every row's fields once per build and stores them in one contiguous buffer per board. Fields and rows are separated by `\n`. `memchr::memmem` scans the buffer in one pass with SIMD (SSE2, AVX2 or NEON). Each matching row is reported once, in board order.
- A match never spans two fields. A search that contains `\n` matches nothing (`count: 0`).
- An empty search, or one that folds to an empty string, matches every row.
- Hits keep their full-board rank, so the first hit of a search can have any rank.

Example: `GET leaderboard/students/?search=jose&perPage=5` returns up to five students whose name or muid contains "jose", "José" or "JOSE", each with its rank on the whole board.

## Profile pictures

Student rows carry `profile_pic`: `{BE_DOMAIN_NAME}/muback-media/user/profile/<user_id>.png` when the file exists, otherwise `null` ([media.md](../platform/media.md)).
- Each build lists `MEDIA_ROOT/user/profile/` once (`MediaStore::list_ids`) and stores one `pic` flag per row. Serving a board touches no file.
- A picture that is uploaded or removed shows on the boards after the next build.
- A missing directory means no pictures. If the directory cannot be read, the build logs a warning and that snapshot shows no pictures; the boards are still built.
- College rows have no picture.

## Response shapes

Every answer is the standard envelope (`{"hasError": false, "statusCode": 200, "message": {"general": []}, "response": ...}`). The examples show the `response` value. Field names and key order are Django's.

`students/` and `students-monthly/`, top 20:

```json
[
  {"muid": "learner-a@mulearn", "full_name": "Learner A", "total_karma": 15230,
   "institution": "Example College of Engineering",
   "profile_pic": "https://api.example/muback-media/user/profile/0d6f1c2e-5b7a-4c1e-9d3b-2f1a8e4c6b90.png"},
  {"muid": "learner-b@mulearn", "full_name": "Learner B", "total_karma": 14810,
   "institution": null, "profile_pic": null}
]
```

`institution` is the title of the user's first College link (lowest `user_organization_link.id`), or `null`.

Paged (`?pageIndex=2&perPage=20`, first row shown):

```json
{
  "data": [
    {"muid": "learner-u@mulearn", "full_name": "Learner U", "total_karma": 9120, "rank": 21,
     "institution": "Example College of Engineering", "profile_pic": null}
  ],
  "pagination": {"count": 36119, "totalPages": 1806, "isNext": true, "isPrev": true, "nextPage": 3}
}
```

`college/`, top 20:

```json
[{"id": "5c1d…", "code": "EXC", "title": "Example College of Engineering", "total_karma": 812345, "total_students": 1520}]
```

`college-monthly/`, top 20 (note `students` comes before `total_karma`):

```json
[{"id": "5c1d…", "code": "EXC", "title": "Example College of Engineering", "students": 87, "total_karma": 23110}]
```

Paged college rows add `rank` as the last key. An empty board's top 20 is `[]`.

These routes fail only while the process has no snapshot yet: 504 when the request deadline passes first, otherwise the 500 envelope (with `error_id`) after the 60 s wait.

## Roles

- **Caller:** roles play no part. The routes are public and read no token.
- **Student boards:** a person appears only with a `Student` role link (any state) and the other eligibility conditions above. Other roles, such as `Mentor` or `Enabler`, neither add nor remove anyone: a Student who is also a Mentor is listed.
- **College boards:** no role is read. The all-time board reads stored totals. The monthly board counts the karma of every member, whatever their roles.

The role catalogue is in [roles/](../../roles/README.md).

## Data

Read only. Each build runs these queries (`repo.rs`); requests read no table.

| Table | Columns | Used for |
|---|---|---|
| `user` | `id`, `muid`, `full_name`, `suspended_at`, `suspended_by`, `exist_in_guild` | student rows, eligibility |
| `user_role_link`, `role` | `user_id`, `role_id`; `id`, `title` | `Student` link |
| `user_organization_link` | `id`, `user_id`, `org_id` | College membership, first college, monthly college members |
| `organization` | `id`, `code`, `title`, `org_type`, `cached_total_karma`, `cached_member_count` | college rows, institution titles |
| `wallet` | `user_id`, `karma`, `updated_at`, `created_at` | all-time karma and ties |
| `karma_activity_log` | `user_id`, `karma`, `appraiser_approved`, `created_at` | monthly totals |
| `intern_karma_activity_log` | `user_id`, `karma`, `created_at` | monthly totals |

Files: one directory listing of `MEDIA_ROOT/user/profile/` per build.

## Caching and freshness

- Every answer comes from the snapshot. The next build starts one interval after the previous one ends (60 s by default, `MULEARN_RS_BOARD_REFRESH_SECS`), so a board is at most about one interval plus one build old. Up to 60 s of staleness is accepted ([ADR 0016](../../adr/0016-sixty-second-freshness.md)).
- Board pictures follow the same snapshot.
- The four top-20 bodies are serialized once per build. The paged form is built per request from the snapshot's columns.
- Each process holds its own snapshot ([ADR 0006](../../adr/0006-in-memory-ranked-snapshot.md)). Two processes can be one build apart.

## Changes from Django

| # | Django on `dev` | Rust |
|---|---|---|
| B5 | `api/leaderboard/boards.py:37`: the monthly student board sums every karma log of the month, whatever its review state. | Approved logs plus intern logs only ([ADR 0011](../../adr/0011-monthly-board-counts-approved-karma.md)). |
| B7 | `boards.py:120` searches the all-time boards with SQL `icontains` (accent- and case-insensitive). `boards.py:138` searches the cached monthly lists with Python `casefold` (`utils/utils.py:231`, case-insensitive only). | One fold for all four boards. |
| B8 | `utils/utils.py:582`: the month range is built from naive `datetime.utcnow()` values. | An explicit UTC half-open range. |
| B20 | `utils/utils.py:124`: `pageIndex` below 1 returned the last page. | Page 1. |
| P1 | `boards.py:116`: a paged or searched request to `students/` or `college/` numbered the whole board with a `ROW_NUMBER()` window in SQL. | A slice of the snapshot. |
| P2 | `boards.py:65`: the monthly college board was computed on a cache miss, 72–75 s cold on 50,000 users ([ADR 0006](../../adr/0006-in-memory-ranked-snapshot.md)). | One aggregate query per build, in the background. |

Freshness also changed. Django cached the top 20 of `students/`, `students-monthly/` and `college-monthly/` for up to 13 hours (`mu_celery/leaderboard_cron.py:10`) and the ranked monthly lists for 15 minutes (`api/leaderboard/leaderboard_view.py:33`). It ran `college/` and the paged all-time boards live. Rust serves all of them from the 60 s snapshot.

Unchanged: eligibility, the all-time order and its ties (`boards.py:23`), the monthly college sums (`boards.py:65`), field names, key order, and the top 20 without `rank`.

## Tests

Integration (`crates/server/tests/api/leaderboard.rs`):
- `student_boards_rank_page_and_search`: for both student boards, the top 20 is sorted and has no `rank`; keys are in Django's order; page 1 of 20 equals the top 20 with ranks 1–20; a search keeps the full-board rank; a page past the end and a bad `pageIndex`; a `\n` search gives `count: 0`; the picture URL of the top student; the prepared body is returned byte for byte, as `application/json`.
- `college_boards_use_django_key_order`: key order of both college boards; page 2 of 5 has ranks 6–10; a lower-case code search finds the College.
- `first_requests_wait_for_the_first_snapshot`: a request sent before the first build waits for it.
- `ops.rs::unknown_routes_get_the_json_404_and_a_request_id`: `DELETE leaderboard/students/` gets 405.

Unit:
- `boards.rs`: `student_rows_use_the_picture_column_and_top_bodies_match`, `college_keys_follow_django`.
- `snapshot.rs`: `institutions_take_the_first_link`, `board_keeps_order_and_indexes_ranks`.
- `haystack.rs`: `fields_match_separately_and_rows_once`; the property test `agrees_with_a_per_field_scan` (the buffer scan finds the same rows as a per-row, per-field scan); the doc test on `Haystack::matching`.
- `platform`: `pagination.rs` and `search.rs` tests ([pagination-and-search.md](../platform/pagination-and-search.md)).

Parity (`tools/parity.py`): each seed sends four pages, five searches and the top 20 to each board, and six `students/` edge cases (`pageIndex=0`, `-3`, `abc`, `perPage=0`, `abc`, `pageIndex=99999`). Search terms are drawn from fragments of real names and college titles and from the fixed terms "jose", "JOSÉ", "nino", "müller", "muller", "ß", "  ", "%" and "_". Rules `r_b5`, `r_b7` and `r_b20` recompute the expected answer before they class a difference as INTENDED. In the recorded run (`bench/results/parity.json`, 5 seeds), every page, search and top-20 request to `students/` and `college/` matched Django. Every monthly student difference was classed B5, one monthly college search B7, and the ten `pageIndex=0` and `-3` requests B20.
