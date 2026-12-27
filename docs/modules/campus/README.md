# Campus (`crates/campus`)

The campus module owns the pages of people who look after colleges. Wave 3 builds it in parts:

- **`campus::scope`**: which colleges a page covers (a college, a district, a zone, an Enabler's campuses or the whole platform) and who counts as a member of them. Every card, list, rank, chart and file of the module reads members through this one definition, and the later campus pieces (the campus staff pages) use it too.
- **`campus::region`**: the zonal and district dashboards, one implementation for both, mounted under `dashboard/zonal/` and `dashboard/district/`.
- **`campus::enabler`**: the enabler workspace under `dashboard/enabler/`: an Enabler's campuses, their summary and report, and the Enabler's private follow-up notes on each campus.
- **`campus::college`**: the campus pages of one college under `dashboard/campus/`: the staff home, details, charts and member lists of the caller's college, and the pages any login reads about any college.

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
- **Details** read the region's members in one aggregate query: `total_members`, `karma` (the sum of their wallets, 0 without any), `active_members` (members with an appraiser-approved karma log in the current UTC calendar month) and the lead. The zonal lead is the caller, as in Django. The district lead is the district's member holding a verified, active District Campus Lead link, the oldest link first, then by name. `rank` is the region's place among every zone (or every district) of the platform by its members' karma, ties by name, then id; a region without members is not ranked. The ranking is summed in one query and kept 60 seconds in the process (`RANKS_TTL`), and so are the region's figures (per caller for a zone, whose lead is the caller): a zone's aggregate reads every member's wallet and month of logs, about 150 ms of MySQL for 6,000 members. Django's ranking keys in Redis are neither read nor written.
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

## The campus pages

| Part | Routes (`dashboard/campus/…`) | Methods | Access | Status |
|---|---|---|---|---|
| Home summary and funnel | `home-summary/`, `member-funnel/` | GET | a verified College link | served |
| Circle health and recent circles | `circle-health/`, `recent-activity/` | GET | same | served |
| Own charts | `student-level/`, `weekly-karma/` | GET | same | served |
| Details | `campus-details/` | GET | campus staff | served |
| Student list and file | `student-details/`, `student-details/csv/` | GET | same | served |
| A member's karma timeline | `students/<muid>/activity/` | GET | same, members of their college | served |
| Campus list | `campus-list/` | GET | any login | served |
| A college's charts | `student-level/<org_id>/`, `weekly-karma/<org_id>/` | GET | same | served |
| A college's page and clusters | `<org_id>/`, `<org_id>/karma-by-cluster/` | GET | same | served |
| A college's leaderboard | `<org_id>/leaderboard/` | GET | same; staff fields for its staff | served |
| Old student list | `student-list/` | none | | 405 (W3-CMP-2) |

The fixed paths win over `<org_id>/` (axum matches static segments first). Every other method answers 405. The caller's college is their newest verified College link (`users::org_verify::campus_college`; owner default Q-B1). **Campus staff** hold a verified, active Campus Lead, Lead Enabler or Enabler role link (`campus.read`), or an approved, active campus mentor grant for that college (`campus::scope::campus_mentor`). Others get 403 with Django's text; staff without a college get 400 "User have no organization" (owner default B-Q9). The home pages answer 404 `CAMPUS_NOT_FOUND` without a college, as in Django; the own charts answer 400 "User have no organization". An `<org_id>` that is not a College is 400 "College not found" (page) or "Campus not found" (the others).

- **Members** are the scope's: verified College links of active accounts, each person once. Each is shown on their member link, their newest verified link to the college, which gives the join date, graduation year, department and alumni flag.
- **Home summary** (`home-summary/?period=7d|30d|60d|90d`, default `30d`): the campus head, four cards (active members, total karma, active circles, campus rank), the funnel, circle health and the ten newest circles, read in parallel. "Active" is approved karma in the period; each delta compares the period with the one before it; total karma's delta is the karma earned in the period. The campus rank is its place by `cached_total_karma` among colleges with members, as on the details page.
- **Funnel**: `registered` (active accounts with any link to the college), then of its members: `onboarded` (all of them), `active` (approved karma in 30 days), `level_2_plus` and `circle_lead` (leading one of its circles); each with its share of `registered` (`max`), rounded to two places.
- **Circle health**: each circle of the college with its accepted members, its meetings in 30 days and its last meeting, by id. **Recent circles** take `limit` (default 10, clamped to 1–50; not an integer is 400) and come newest first, with their creators' pictures read in one batch.
- **Charts**: members per level by `level_order`, and approved karma per UTC day for the last seven days, zeros included, in one grouped query.
- **Details** (`campus-details/`): totals, active members (30 days), karma of the last 7 and 30 days, the campus level, the active chapters, the rank, the Campus Lead and the Lead Enabler (the first link of each), and the social links, in parallel. Office holders are held role links of members, by link id.
- **The public page** (`<org_id>/`): the college's head, totals, rank, offices, execom (titles flagged `is_execom_role`), the ten members with most karma (ties by wallet creation, then id), active chapters with their members' karma, clusters and social links; every picture in one batch. **Clusters** sum members' karma by the IG category of their first active LEARNER link; members without one are `unclustered`.
- **The student list** shows each member's `user_id`, name, μID, karma, rank, level, join date, last karma date, graduation year, department, alumni flag, active LEARNER IG links and accepted circles. It filters by `is_alumni` (when present: `true` in any case keeps alumni, anything else the others), `ig` and `category` (one IG link matching both); ranks are among the members the filters keep, the search aside. It searches name and level name and sorts by `full_name`, `muid`, `karma`, `level`, `join_date`, `email`, `mobile` or `is_alumni`, then by id.
- **The file** "Campus Student Details.csv" has Django's twelve columns (no `user_id`), keeps the filters and the search, and streams every row by id, gzip-compressed. Each download first writes a `USER_EXPORT` audit row with the route `campus/student-details/csv/`, the college and the number of rows.
- **The leaderboard** ranks a college's members among all of them and lists them in rank order, then id. Any login reads names, μIDs, karma, rank, level, IG and circle counts and pictures; the dates, graduation year, department and alumni flag are only for the college's staff, and only staff can filter by `pass_out_year` or `is_alumni` or sort by `join_date`, `graduation_year` or `is_alumni` (owner default B-Q3). Everyone filters by `ig_id` and `category` and searches name and μID.
- **The activity timeline** lists a member's karma logs newest first, with the task, its IG (left out when there is none), the karma and `Approved`, `Rejected` or `Pending`; it searches the task title and IG name. An unknown μID is 400 "Student not found"; a person who is not a member of the caller's college is 400 "Student not found in this campus".

## Campus role writes (`campus::manage`)

| Page | Path under `/api/v1/dashboard/campus/` | Methods | Who | Status |
|---|---|---|---|---|
| Student type | `change-student-type/<member_id>/` | PATCH | Campus Lead, Lead Enabler (`campus.manage`) | served |
| Lead transfers | `transfer-lead-role/`, `transfer-enabler-role/` | POST | the Campus Lead only (owner default B-Q2) | served |
| IG lead seat | `transfer-ig-role/` | GET, POST | `campus.manage` | served |
| Execom | `execom/` | GET, POST | GET campus staff; POST `campus.manage` | served |
| Execom removal | `execom/<member_id>/` (a role link id) | DELETE | `campus.manage` | served |
| Execom role directory | `execom/roles/` | GET, POST | GET campus staff; POST `campus.manage` | served |
| Member search | `execom/search/?q=` | GET | campus staff | served |
| Campus mentor nomination | `assign-mentor/` | POST | `campus.manage` | served |
| Old execom combinations | `DELETE execom/`, `GET` and `POST execom/<member_id>/` | none | | 405 (W3-CMP-1) |

- **Whom a write names**: a current member of the caller's college: an active account whose newest verified College link is that college, that link not an alumnus's (`campus::manage::members`). **The holder of an office** at the college is a held link of someone whose campus is the college.
- **Every role change** runs in one transaction: it locks the caller's and the named accounts' rows first (in id order, ADR 0017), then the role links it changes; it writes an audit row (`CAMPUS_LEAD_TRANSFER`, `CAMPUS_ROLE_GRANT`, `CAMPUS_ROLE_REMOVE`, owner default B-Q7) and, once committed, drops the changed users' cached roles here and in Django and sends the bot `user-role<|=|>update<|=|><user_id>` for each.
- **Transfers** keep Django's order and texts: the field ("Required data is missing"), the account ("Can't find the user"), the caller's college ("User have no organization"), the target a current member ("Can't find the user in your college"), not the caller, the role row ("Can't find the role"), then the target's own link ("User already has this role."). A pending, inactive or revoked link of the target is verified again. The college's holder loses the role; a college with two holders is refused: "Your campus has more than one {title}. Ask an admin to remove the extra role links first."
- **The IG lead seat**: `GET` lists the codes of the college's active chapters in code order; `POST` takes `new_ig_muid` and `ig_code` (compared without case), needs an active chapter ("Interest Group chapter not found in your campus"), makes the role `"{code} CampusIGLead"` when it is missing, hands it over as above and sets the chapter's lead. The group's other roles and directory entries Django made on the way are not made here.
- **Execom** (`GET`): the held Campus Lead, Lead Enabler and execom-flagged links of current members, by link id, with Django's row keys. **A grant** (`POST`, `muid` and `role_title`) refuses every `RoleType` title and interest-group role pattern however it is spelt ("Cannot assign highly privileged system role: …", or "'…' is an Interest Group role. Use transfer-ig-role or the chapter settings instead."); the Campus Lead and the Lead Enabler are refused after the membership check and change through their transfers. The title must be Enabler or in the directory; a role row of another feature is refused; a missing one is made, flagged as an execom role and spelt as the directory spells it. **A removal** takes an execom-flagged link of a current member (else "Role link not found or not part of this campus"), never the Campus Lead or the Lead Enabler, and clears the matching chapter seat when its holder sits in it.
- **The directory** lists its titles that are no system title, and Enabler, sorted. A new title (`role_title`, spaces collapsed, Python's `str.title()` spelling, at most 75 characters) is refused when it is or folds to a system title or an interest-group pattern; one already there answers "Role already exists" with the stored row.
- **The search** returns the first 20 current members whose name or μID contains `q` (stripped, required), by name then id, with their pictures in one batch.
- **The nomination** (`muid`) writes, in one transaction under both accounts' locks, a `PENDING` `CAMPUS_MENTOR` application for the college that expires in 14 days, the student's mentor profile when missing and their notification, with Django's texts; a pending or approved application or an active grant for the college is refused.
- The execom routes say "User has no organization" and the campus views "User have no organization", as in Django.

## Chapters, activity, social links and sessions (`campus::chapters`, `activity`, `social`, `sessions`)

| Part | Routes (`dashboard/campus/…`) | Methods | Access | Status |
|---|---|---|---|---|
| IG chapters | `ig-chapters/`, `ig-chapters/<chapter_id>/` | GET; POST; PATCH, DELETE | staff read (GET), `campus.manage` | served |
| Join and leave a chapter | `ig-chapters/<chapter_id>/join/`, `…/leave/` | POST, DELETE | any login, a member of the chapter's college | served |
| Groups and their members | `igs/`, `igs/<ig_id>/members/` | GET | staff read | served |
| Learning circles and their members | `learning-circles/`, `learning-circles/<circle_id>/members/` | GET | staff read | served |
| Events and their tags | `events/`, `events/distribution/` | GET | staff read | served |
| Charts | `analytics/karma-trend/`, `analytics/growth/` | GET | staff read | served |
| Social links | `social-links/`, `social-links/<link_id>/` | PUT, DELETE | `campus.manage` | served |
| Showcase | `showcase/` | GET, PATCH | staff read (GET), `campus.manage` | served (nothing reads it yet; a retirement candidate) |
| Sessions | `sessions/list/` | GET | any login with a college | served |

**Staff read** is `campus.read` (a verified, active Campus Lead, Lead Enabler or Enabler link) or an active campus mentor grant of an approved mentor application for the caller's college; `campus.manage` is a Campus Lead or Lead Enabler link. The caller's college is their newest verified College link (`users::org_verify::campus_college`, owner default Q-B1). The order of checks is Django's: the token (403 with `statusCode` 1000), the role (403 "You do not have the required role to access this page.", owner default B-Q9), then the college. Without a college each view keeps its Django answer: 400 "User have no organization" (chapters, social links, showcase), 400 "User has no organization" (events), 404 "User is not linked to a campus" with `message.error_code` `CAMPUS_NOT_FOUND` (groups, circles, charts), and on `sessions/list/` HTTP 400 with `statusCode` 404 "You are not associated with any campus.". Every other method on these paths answers 405.

- **Members** of the college are verified College links of active accounts, each person once (`Scope::members`).
- **Chapter list** (`GET ig-chapters/`): the college's active chapters by group id, not paged, each with the group's name, code and pictures, the lead and co-lead (`lead_id` and `co_lead_id` left out when the seat is empty, as DRF left them out), the description, the icon link and `campus_ig_member_count` (members who are active learners of the group).
- **Chapter create** (`POST`): `ig` (required, a group id), `description`, `icon_link` (an `http(s)` link, at most 500 characters) and `lead` (a μID, or null). Any other key is DRF's "Unknown field.". A group with an active chapter at the college is 400 "An active IG chapter already exists for this campus and IG."; a deleted one comes back with its id. The lead must be a verified, non-alumni member of the college on an active account (400 "The lead must be a member of this campus."). The create makes the group's role titles and the campus role catalog rows of the two seats when missing, then seats the lead. Answers "IG Chapter created successfully".
- **Chapter edit** (`PATCH ig-chapters/<chapter_id>/`): `description`, `icon_link`, `lead` (null empties the seat) and `is_active`; only the fields sent change. A chapter that ends the request inactive holds no seats. An id that is not one of the college's chapters is 400 "IG Chapter not found". Answers "IG Chapter updated successfully".
- **Chapter delete** (`DELETE`): empties both seats and marks the chapter inactive. Answers "IG Chapter deleted successfully".
- **Seats.** The lead seat carries the role `"{code} CampusIGLead"` and the co-lead seat `"{code} CampusIGCoLead"`. A move changes the chapter column, removes the old holder's link (unless they hold the same seat in another active chapter of the group), adds a verified link for the new holder and writes one `CAMPUS_ROLE_GRANT`, `CAMPUS_ROLE_REMOVE` or `CAMPUS_LEAD_TRANSFER` audit row, in the write's transaction. After the commit the changed users' cached roles are dropped and the Discord role updates go out (`bulk-role` update or delete). Each write first locks the caller and the named lead, in id order (ADR 0017): a caller suspended or erased meanwhile gets 400 "User not found".
- **Join** (`POST …/join/`): the chapter must be active (400 "Campus IG Chapter not found or inactive"), the caller must have a college (400 "You must be a verified college member to join a Campus IG Chapter") and it must be the chapter's (400 "You can only join an IG Chapter from your own campus"), and the group must be active (400 "Interest Group not found or inactive"). Then the interest-group join runs: 400 "You are already a member of this Interest Group", or 400 "Cannot join more than N interest groups" at the level's cap. Answers "Successfully joined the Campus IG Chapter".
- **Leave** (`DELETE …/leave/`): an active chapter (400 "Campus IG Chapter not found"), the caller's own campus (400 "You can only leave an IG Chapter from your own campus") and an active learner link (400 "You are not an active member of this Interest Group"), which stays, inactive, stamped to the second. Answers "Successfully left the Campus IG Chapter". Join and leave refresh the cached group lists.
- **Groups** (`igs/`): the groups the college's members learn in (active learner links), with `campus_member_count` and pictures, paged; search on name and code, `sortBy` `name` or `member_count`, then id. **Group members** (`igs/<ig_id>/members/`) and **circle members** (`learning-circles/<circle_id>/members/`, accepted members of a circle of the college): `{user_id, full_name, muid, karma, level}` (karma 0 without a wallet), paged; search on name and μID, `sortBy` `full_name` or `karma`, then id.
- **Learning circles** (`learning-circles/`): the college's circles with the group's name, `member_count` (accepted members, each once), `meeting_count` and `last_meeting_time`, in one query; search on the title, `sortBy` `name` or `member_count`, then id.
- **Events** (`events/`): live events (not deleted) scoped `campus` or `campus_ig` to the college, drafts left out unless `status` asks; filters `status`, `scope`, `event_type`, `date_from` and `date_to` (UTC dates, `date_to` taking its whole day); search on the title, `sortBy` `start_datetime` or `interest_count`, then id. **Tags** (`events/distribution/`): `{"data": [{tag, event_count}]}`, each tag once per event, most used first, ties in event order, drafts left out.
- **Charts.** `analytics/karma-trend/` sums the members' approved karma per UTC day over `days` days (as Python's `int()` reads it, clamped to 1–365; 7 when missing or unreadable). `analytics/growth/` answers two cards, members who joined (a verified, non-alumni link made in the window) and circles formed, in the last 30 days against the 30 before. Each answer is kept 15 minutes per college (and `days`) in the process, empty ones too; Django's Redis keys are neither read nor written.
- **Social links** (`PUT social-links/`): `platform` (one of `instagram`, `linkedin`, `twitter`, `facebook`, `youtube`, `discord`, `github`, `website`, `other`; else 400 "Invalid platform. Must be one of: …") and `url` (an `http(s)` link, at most 500 characters), saved as the college's one link of that platform. `DELETE social-links/<link_id>/` removes one of the college's links (400 "Social link not found" for any other id). Field errors are in `message`.
- **Showcase** (`showcase/`): `GET` answers `{org_id, about, hero_image, highlights, gallery, testimonials, contact_email, contact_phone, updated_at}` or 400 "Showcase not found for this campus". `PATCH` writes only the fields sent, making the row on the first (`highlights`, `gallery` and `testimonials` start as `[]`); `org_id` and `updated_at` are read only. Answers "Campus showcase updated successfully".
- **Sessions** (`sessions/list/`): the college's campus sessions that are not deleted, paged; search on title and description, `sortBy` `created_at` or `starts_at`, then id. A holder of `campus.view_sessions` (verified Admins, Campus Leads and Lead Enablers), or an approved campus mentor of the college, sees every status (and may filter by `status`) and every meeting link; anyone else sees the scheduled sessions and the meeting link only of sessions they created, asked for or take part in (one query per page).
- Each social-link and showcase write locks the caller's row first; a caller suspended or erased meanwhile gets 400 "User not found".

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
| W3-CMP-2 | `student-list/` is not served (405). Django failed with a 500 on every call. |
| W3-CMP-3 | Student list and leaderboard rows carry `user_id`. The leaderboard counts `lc_count`; Django always sent 0. |
| W3-CMP-8 | Office holders, execom and leads are verified, active role links of members only, by link id. |
| W3-CMP-9 | Each member shows once, on their member link, and every filter reads that link. Chapter counts and karma count each member once; the top learners skip suspended accounts and break ties by id. |
| W3-CMP-10 | The home cards show the asked period, deltas against the previous period and the campus rank. "Active" is approved karma in 30 days (in the period on the home cards) on every campus page. |
| W3-CMP-11 | A `limit` that is not an integer is 400, and the limit is clamped to 1–50. Django failed with a 500. |
| W3-CMP-13 | The pages read in a few bounded queries, with no query per row; the file streams by id. Django loaded and ranked every wallet of the platform in Python. |
| W3-CMP-17 | Staff refusals are 403 with Django's text (owner default B-Q9). |
| W3-ZD-4, -7, -9, -11 | The campus pages use the shared scope: the same members, levels by `level_order`, and ranks where equal wallets share a place. The leaderboard's default order is the rank order, then id. |
| W3-CMP-18, -23 | Sensitive: see the confidential list (owner defaults Q-B1 and B-Q3). |
| W3-CMP-1 | `DELETE execom/`, `GET execom/<member_id>/` and `POST execom/<member_id>/` are not served (405). Django answered 400 "member_id is required" to the first and failed with a 500 on the others; no client calls them. |
| W3-CMP-3 | `change-student-type/` answers 400 "Student not found" for someone who is not a member of the college, requires `is_alumni`, and writes only that flag, on the member link. Django failed with a 500, and an empty body cleared the flag. |
| W3-CMP-4 | `transfer-ig-role/` needs an active chapter. |
| W3-CMP-7 | Every campus role change writes an audit row and, after commit, a Discord role update for each changed user; the mentor nomination is audited. |
| W3-CMP-8 | `execom/` lists held links of current members only. |
| W3-CMP-12 | Execom titles are compared folded (case, accents, runs of spaces), as the role and directory columns' collation compares them; a title is looked up with its spaces collapsed. |
| W3-CMP-13 | The execom role list is one query; the execom list and the search read pictures in one batch. |
| W3-CMP-17 (role writes) | A transfer or grant to someone with a pending, inactive or revoked link verifies that link again. Django answered "User already has this role." and left it pending. |
| W3-CMP-18 (role writes), -19 to -22 | Sensitive: see the confidential list (owner defaults Q-B1, B-Q2, B-Q4 and B-Q5). |
| W3-CMP-1 | `GET` and `POST ig-chapters/<chapter_id>/`, `PATCH` and `DELETE ig-chapters/`, `DELETE social-links/` and `PUT social-links/<link_id>/` are not served (405). Django failed with a 500 on each; no client calls them. |
| W3-CMP-4 | Creating a chapter of a group whose chapter was deleted makes that row active again, keeping its id (owner default B-Q6); Django failed with a 500 on the unique key. Leaving needs an active chapter. |
| W3-CMP-5 | A chapter delete, or a PATCH that leaves it inactive, empties both seats and removes both role links in one transaction; `lead: null` empties the lead seat. Django removed only the lead's link and ignored `lead: null`. |
| W3-CMP-6 | Joining a chapter goes through the interest-group join: the group must be active, the level caps the number of groups (3, or 6 from level 5), the caller's row is locked and the group starts at level 1. |
| W3-CMP-7 | Every seat move writes an audit row in its transaction and, after commit, drops the changed users' cached roles and sends a Discord role update (owner default B-Q7). |
| W3-CMP-9 | Chapter member counts, group and circle members, the karma trend and the growth cards count each member once, on verified links of active accounts; group counts read active learner links only. |
| W3-CMP-12 | The session type is compared in SQL, so sessions stored as `campus_session` are listed. |
| W3-CMP-13 | The chapter list reads both seats in its query (Django read each co-lead with one query per row); each circle's members and meetings are counted over their own tables, not over their cross join. |
| W3-CMP-14 | Empty analytics answers are cached like the others. |
| W3-CMP-15 | The showcase checks `hero_image` (an `http(s)` link) and `contact_email`, and answers field errors in `message`. It is ported, though nothing reads it yet. |
| W3-CMP-16 | A social link is saved with one upsert on the college and platform; two saves at once no longer fail with a 500. |
| W3-CMP-17 | Staff refusals on these routes are 403 with Django's text (owner default B-Q9); Django's two spellings of "no organization" are kept. The tag distribution leaves drafts out, as the list does. |
| W3-CMP-18, -22 | Sensitive: see the confidential list (owner default Q-B1). |
| W3-CMP-25 | An `events/` `date_from` or `date_to` that is not `YYYY-MM-DD` is DRF's 400. Django failed with a 500. |

A college without a district answers 400 like a caller without a college; Django failed with a 500.

On the enabler notes, `PATCH` and `DELETE` with a body that is not a JSON object answer DRF's 400; Django failed with a 500. `PATCH` also needs the campus to be one of the caller's, which Django never checked (owner default E-Q2 keeps only reading and deleting open after a campus goes).

On the role writes, a directory title longer than 75 characters is 400 "Ensure role_title has no more than 75 characters."; Django's insert failed with a 500. The execom role list no longer offers Lead Enabler or chapter seats, which change through their own routes. `transfer-ig-role/` lists codes in code order and the search breaks name ties by id; Django left both orders to the database. The nomination and its notification commit together; Django wrote the notification outside the transaction and ignored its failure.
