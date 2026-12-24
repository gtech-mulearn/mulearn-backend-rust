# Campus (`crates/campus`)

The campus module owns the pages of people who look after colleges. Wave 3 builds it in parts:

- **`campus::scope`**: which colleges a page covers (a college, a district, a zone, an Enabler's campuses or the whole platform) and who counts as a member of them. Every card, list, rank, chart and file of the module reads members through this one definition, and the later campus pieces (the campus staff pages) use it too.
- **`campus::region`**: the zonal and district dashboards, one implementation for both, mounted under `dashboard/zonal/` and `dashboard/district/`.
- **`campus::enabler`**: the enabler workspace under `dashboard/enabler/`: an Enabler's campuses, their summary and report, and the Enabler's private follow-up notes on each campus.

| Part | Routes (`dashboard/zonal/…` / `dashboard/district/…`) | Methods | Access | Status |
|---|---|---|---|---|
| Details card | `zonal-details/` / `district-details/` | GET | `zonal.dashboard` / `district.dashboard` | served |
| Top three | `top-districts/` / `top-campus/` | GET | same | served |
| Students per level | `student-level/` | GET | same | served |
| Student list and file | `student-details/`, `student-details/csv/` | GET | same | served |
| College list and file | `college-details/`, `college-details/csv/` | GET | same | served |

`zonal.dashboard` is a verified, active Zonal Campus Lead role link and `district.dashboard` a District Campus Lead one (Django's `@role_required`; Admins are not let in, as in Django). Every other method on these paths answers 405. The order of checks is Django's: the token (403 with `statusCode` 1000), the role (403), then the caller's region (400 "No college organization linked to this user.").

## Behaviour

- **The caller's region** is the district, and its zone, of the caller's newest verified College link (`users::org_verify::campus_college`, the same college a Campus Lead manages), read with its district and zone in one query. Without a verified College link, or for a college without a district, the pages answer 400.
- **A member** of a college, district or zone is an active account (not suspended, not erased) with a verified link to a College there. A member with several such links counts once. Organisations of other types never count.
- **Details** read the region's members in one aggregate query: `total_members`, `karma` (the sum of their wallets, 0 without any), `active_members` (members with an appraiser-approved karma log in the current UTC calendar month) and the lead. The zonal lead is the caller, as in Django. The district lead is the district's member holding a verified, active District Campus Lead link, the oldest link first, then by name. `rank` is the region's place among every zone (or every district) of the platform by its members' karma, ties by name, then id; a region without members is not ranked. The ranking is summed in one query and kept 60 seconds in the process (`RANKS_TTL`); Django's ranking keys in Redis are neither read nor written.
- **Top three** are the zone's districts or the district's colleges (by code) with the most member karma, in rank order, ties by name, then id. A member linked to two colleges of one district counts once for that district.
- **Students per level** lists every level by `level_order` with the number of the region's members at it.
- **The student list** shows each member's name, μID, karma, rank and level. A member's rank is 1 + the number of the region's members whose wallet is ahead of theirs (more karma, or the same karma and a later update, or both and an earlier creation), so equal wallets share a rank; a member without a wallet has no rank and no karma (`null`, as in Django). The page's ranks are read in one query. It searches the name and the level name, and sorts by `full_name`, `muid`, `karma` or `level` (the level's order), always then by id; without a known `sortBy` the order is the id.
- **The college list** shows each college's id, title, code, level (as text, as Django's serializer did) and lead. A college's lead is a member of it holding a verified, active Campus Lead link, the oldest link first, then by name; the leads of a page are read in one query for its colleges only. It searches title and code, and sorts by `title`, `code` or `level`, always then by id; without a known `sortBy` the order is the id.
- **Files.** `student-details/csv/` ("Zonal Student Details.csv" / "District Student Details.csv") holds every member by id with the list's columns and ranks; `college-details/csv/` ("Zonal College Details.csv" / "District College Details.csv") every college by id. Both ignore the search and sort, as in Django, are gzip-compressed and streamed page by page. Each download first writes a `USER_EXPORT` audit row (`users::export`) with the exporter, the route (`zonal/student-details/csv/` and so on), the region and the number of rows. One user downloads at most 20 files an hour across the four file routes (`EXPORTS`; times `MULEARN_RS_THROTTLE_FACTOR`), then gets DRF's 429.

## The enabler workspace

| Part | Routes (`dashboard/enabler/…`) | Methods | Access | Status |
|---|---|---|---|---|
| Home summary | `home-summary/` | GET | `enabler.workspace` | served |
| Campus list and one campus | `campuses/`, `campuses/<campus_id>/review/` | GET | same | served |
| Notes | `campuses/<campus_id>/notes/` | GET, POST, PATCH, DELETE | same, own notes | served |
| Report | `reports/` | GET | same | served (no client; a retirement candidate, E-Q4) |

`enabler.workspace` is a verified, active Enabler or Lead Enabler role link (owner default E-Q1); a Lead Enabler has exactly an Enabler's powers. The order of checks is Django's: the token (403 with `statusCode` 1000), the role (403), then the route's own checks. Every other method on these paths answers 405.

- **An Enabler's campuses** are the colleges of every verified College link the Enabler holds (owner default E-Q2). Pending links and organisations of other types are not campuses.
- **Students** of the campuses are their members (verified College links of active accounts, each person once), the Enabler left out (owner default E-Q3).
- **Home summary** (`home-summary/`): `total_campuses`, `total_students` and `total_karma` (the students' wallets, each once; 0 without any), in one query.
- **Campus list** (`campuses/`): `{id, college_name, campus_code, zone, org_type}` per campus, the zone's name read in the same query (`null` for a college without a district). It searches title and code; `sortBy` is ignored as in Django, and the rows come by title, then id. **One campus** (`campuses/<campus_id>/review/`) answers the same row, or 400 "Not assigned to this campus" for any other id.
- **Notes** are private to their author: an Enabler sees, edits and deletes only their own notes on a campus. A row is `{id, enabler_name, note, status, priority, follow_up_date, created_at, updated_at}`.
  - `GET` lists the caller's notes on the campus, newest first, then by id; it searches the text and ignores `sortBy`. It needs no assignment: an Enabler still reads their notes on a campus that is no longer theirs (owner default E-Q2).
  - `POST` needs the campus to be one of the caller's (400 "Not assigned to this campus"), then a body with `note` (required, trimmed, at most 65,535 bytes), `status` (`open` or `closed`, default `open`), `priority` (`low`, `medium` or `high`, default `medium`) and `follow_up_date` (`YYYY-MM-DD` or null, not before today's UTC date). Status and priority match without regard to case and are stored lowercase. The serializer's read-only keys (`id`, `enabler_name`, `created_at`, `updated_at`) are ignored; any other key is DRF's 400 `{key: ["Unknown field."]}` in `response`, with `message.general` empty. It answers "Note added successfully" with the new note.
  - `PATCH` needs the campus to be the caller's, then `note_id` in the body (400 "note_id is required"), then the caller's own note on that campus (400 "Note not found"); the other keys are checked as POST checks them, none required. It writes only the fields sent, with the editor and the time, and answers "Note updated successfully" with the note.
  - `DELETE` takes `note_id` in the body and removes the caller's own note on that campus, even when the campus is no longer theirs (owner default E-Q2), answering "Note deleted successfully" and `{}`.
  - Each write is one transaction that first locks the caller's row (ADR 0017), so their links cannot change before the commit; a caller suspended or erased meanwhile gets 400 "User not found". A body that is not a JSON object is DRF's 400.
- **Report** (`reports/`): Django's shape and numbers: `period` `"30d"`, `summary` `{assigned_campuses, active_campuses (= assigned), at_risk_campuses: 0, followups_closed, followups_pending}` and one `{campus_id, campus_name, followups_pending}` per campus, by title then id. The follow-ups are the caller's own notes on their campuses, `open` and `closed` compared in SQL (case-insensitive), in one query.

## Changes from Django

| Number | Change |
|---|---|
| W3-ZD-1 | `active_members` reads the whole current UTC month. Django's window began at the current time of day on the 1st and was empty every December. |
| W3-ZD-2 | `active_members` counts members with an appraiser-approved log once each, not log rows (owner default C-Q3). |
| W3-ZD-3 | The region rank orders regions by their members' total karma. Django grouped by region and college creation date and kept one college's sum per region. |
| W3-ZD-4 | Every figure, list, rank and chart counts the same members: verified College links of active accounts, each person once (owner default C-Q2). Django counted pending links, suspended accounts and people with two links twice, differently per card. |
| W3-ZD-5 | Lead columns read verified, active role links of members only, the oldest first, then by name. Django showed pending and revoked links, in arbitrary order. |
| W3-ZD-6 | Every list has a total order (`… , id`), an unknown `sortBy` keeps the default order, and the college list sorts by `level` too. |
| W3-ZD-7 | The top three come in rank order, ties by name, and levels by `level_order`. |
| W3-ZD-8 | The details `karma` is 0, not `null`, for a region whose members have no wallet. |
| W3-ZD-9 | Equal wallets share a rank. Django numbered them one by one, so they swapped places between requests. |
| W3-ZD-10 | No change in Rust: the dashboard's zonal and district schemas still require the removed `user_id` and `lead_number` and need a dashboard change before cutover (owner default C-Q5). |
| W3-ZD-11 | One scope implementation for both dashboards and the campus pages. |
| W3-ZD-12 to -14 | Sensitive: see the confidential list (owner default C-Q1 for -12). |
| W3-ZD-15 | Sensitive: see the confidential list. Not fixed in wave 3 (deferred to the owner, C-Q7). |
| W3-ENH-1 | `PATCH notes/` takes `note_id` from the body and edits the note. Django refused `note_id` itself, so no edit ever passed (owner default E-Q5). |
| W3-ENH-2 | The enabler summary sums each student's wallet once and leaves the caller's out. Django summed a wallet once per link. |
| W3-ENH-3 | Students are the campuses' members: verified links of active accounts, each once, the caller left out (owner default E-Q3). Django counted every linked user. |
| W3-ENH-4 | An Enabler's campuses come from the same scope as every campus page (`campus::scope`, owner default E-Q2). |
| W3-ENH-5 | No change in Rust: the report keeps Django's placeholder numbers until the owner decides (E-Q4); its campus rows are ordered by title, then id. |
| W3-ENH-6 | Note `status` is `open` or `closed` and `priority` `low`, `medium` or `high`, case-insensitive, stored lowercase; other values are 400 (owner default E-Q5). |
| W3-ENH-7 | A note longer than 65,535 bytes is a 400. Django let the database refuse it with a 500. |
| W3-ENH-8 | POST and PATCH answer the note in `response` (owner default E-Q5). Django answered `{}`. |
| W3-ENH-9 | Notes come newest first, then by id; campuses by title, then id. Django had no tiebreak and listed campuses in id order. |
| W3-ENH-10 | The note author's name and the campus zone are read in the page query. Django read them once per row. |
| W3-ENH-15 | Sensitive: see the confidential list (owner default E-Q2). |

A college without a district answers 400 like a caller without a college; Django failed with a 500.

On the enabler notes, `PATCH` and `DELETE` with a body that is not a JSON object answer DRF's 400; Django failed with a 500. `PATCH` also needs the campus to be one of the caller's, which Django never checked (owner default E-Q2 keeps only reading and deleting open after a campus goes).
