# Site: public site reads (`crates/site`)

The site module serves the reads behind the public μLearn website and the mobile app's start-up check: counters, interest groups, jobs, the career lab and the public boards, plus the coupon check. Every route is public. Since wave 5 it also holds the media routes: upload grants for the R2 media worker, the worker's two calls, and the media file route.

## Routes

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `app/version/` | public | `mobile_app/views.py::AppVersionAPI` | `{android: {min_version, latest_version, store_url}, ios: {...}}` |
| POST | `dashboard/coupon/verify-coupon/` | public, 10 a minute per client and per code | `coupon_view.py::CouponApi` | Django's fixed discount answer, outside the envelope, below |
| GET | `top100/leaderboard/` | public | `top100_view.py::Leaderboard` | `[{id, full_name, profile_pic, total_karma, org, dis, state, time_}]`, the TOP100 programme board |
| GET | `public/campus-details/{college_code}/` | public, 60 a minute per client | `college_details_views.py::CollegeDetailsAPI` | `{campus_details, top_learners, ig_details, lc_details}` of one college |
| GET | `public/career-lab/ongoing/` | public | `career_lab_views.py::PublicOngoingHiringAPI` | `{data, pagination}` of hiring posts still open |
| GET | `public/career-lab/previous/` | public | `career_lab_views.py::PublicPreviousHiringAPI` | `{data, pagination}` of closed hiring posts |
| GET | `public/enablers/` | public, 60 a minute per client | `common_views.py::PublicEnablerListAPI` | `{data, pagination}` of `{full_name, muid, profile_pic}` (wave 3) |
| GET | `public/external/user/` | public, 100 a minute per client | `external_api_views.py::ExternalUserDetailsAPI` | `{full_name, muid, interest_groups, organizations, profile_pic, karma}` of a public profile |
| GET | `public/global-count/` | public | `common_views.py::GlobalCountAPI` | landing page counters, below |
| GET | `public/gta-sandshore/` | public | `common_views.py::GTASANDSHOREAPI` | `{college: count}` from an outside site |
| GET | `public/list-ig/` | public | `ListIGAPI` | `[{name}]` of the active interest groups |
| GET | `public/ig/list/` | public | `dash_ig_view.py::PublicInterestGroupListApi` | `{interestGroups: [{id, name, leads, mentors, thinktank, impact_projects}]}` |
| GET | `public/ig/{pk}/` | public | `IGDetailAPI` | `{interestGroup: {...}}`, one active group's page |
| GET | `public/jobs/` | public; a login adds eligibility | `job_views.py::PublicJobAPI` | `{data, pagination}` of open job postings |
| GET | `dashboard/company/jobs/all/` | the same | `PublicJobAPI` (its second mount) | the same list |
| GET | `public/leaderboard/top-100/` | public | `common_views.py::BekenAPI` | `[{full_name, karma, interest_groups, organizations}]` |
| GET | `public/list-ig-top100/` | public | `common_views.py::ListTopIgUsersAPI` | `[{userid, muid, full_name, ig_karma, igs}]` |
| GET | `public/list/levels/` | public | `ListAllLevelInfo` | `[{name, tasks}]`, every level with its open tasks |
| GET | `public/profile-pic/{muid}/` | public | `UserProfilePicAPI` | `{image}`: the picture URL, or `null` |
| GET | `public/beat-test-count/` | public | `common_views.py::BeatTestCountAPI` | `{count}`: the beat probe's counter (wave 4d) |
| POST | `media/uploads/` | login, then the purpose's upload rule; media worker set | `media/views.py::MediaUploadRequestAPI` | `{uploads: [{media_id, upload_id, upload_url, upload_token, expires_in, max_bytes}]}` (wave 5) |
| POST | `media/internal/uploads/{upload_id}/complete/` | `X-Media-Service-Key`; media worker set | `MediaUploadCompleteAPI` | `{media_id, status}` |
| GET | `media/internal/{media_id}/resolve/` | `X-Media-Service-Key`; media worker set | `MediaResolveAPI` | `{media_id, storage_key, status, visibility, mime_type}` |
| GET, HEAD | `/muback-media/{*path}` (outside `/api/v1`) | public | `utils/media_serving.py::serve_media` | the file under `MULEARN_RS_MEDIA_ROOT` |

## Behaviour

### `app/version/`

Reads the six `system_setting` rows `app_{android,ios}_{min_version,latest_version,store_url}` by primary key. A missing row is `""`. Keys match exactly: the column's collation would also return `APP_IOS_STORE_URL`, which Django's dictionary lookup does not use, and neither does Rust. Read on every request, so an Admin's change shows at once.

### `public/external/user/`

A profile card for other websites, found by `?muid=` (the last value).

| Case | Answer |
|---|---|
| no `muid`, or an empty one | 400 `muid parameter is required` |
| no active user with that μID | 404 `User not found`; the body's `statusCode` is 400, as Django's `get_failure_response(http_status_code=404)` writes it |
| a private profile, or no settings row | 404 `User not found` ([ADR 0033](../../adr/0033-private-profiles-on-public-reads.md); Django answered 403, W1-B34) |
| more than 100 requests in a minute from one client | 429 `Rate limit exceeded. Maximum 100 requests per minute allowed.` with `Retry-After` |

The card's keys are `full_name, muid, interest_groups, organizations, profile_pic, karma`:
- `interest_groups` are `[{id, name}]` of the groups the user is in now (W1-B42);
- `organizations` are `[{id, title, code, org_type}]` of every organisation link;
- both lists are ordered by the link's id (Django set no order, so it followed MySQL's index);
- `karma` is the wallet's, `null` without one;
- `profile_pic` is the picture URL, or `null`.

Every request counts towards the limit, whatever the answer. The client is the address the trusted proxy recorded, not the first `X-Forwarded-For` entry (W1-B31). The limit allows a burst of 100, then one more every 0.6 s; Django counted 100 in a fixed minute from the first request.

### `public/enablers/`

The enablers the public website may show, paged with `pageIndex` and `perPage`. A user is listed once when all of these hold:
- the account is active (neither suspended nor erased);
- the profile is public: a `user_settings` row with `is_public`; no row counts as private, as on the profile pages;
- a verified, active role link titled `Enabler` (compared in SQL, as Django), not taken back and not expired in the access editor (ACC-6). A Lead Enabler without an `Enabler` link is not listed, as shipped (owner default E-Q7).

`search` matches the full name or the μID. `sortBy` takes `full_name` or `muid` (a leading `-` for descending), then the user id. Without `sortBy`, or with another key: by name, then id. Each row is `{full_name, muid, profile_pic}` and nothing else; `profile_pic` is the picture URL when the file exists, otherwise `null`. The page's pictures are checked in one blocking task.

Two queries per request (count and page). Nothing is cached, so a profile made private leaves the list at once, as on Django. 60 requests a minute per client (DRF's throttle text and `Retry-After`), every answer counted; the client is the address the trusted proxy recorded (W1-B31).

### `public/global-count/`

| Key | Value |
|---|---|
| `members` | every user who is not suspended (Django's `User.objects` leaves suspended users out) |
| `org_type_counts` | `[{org_type, org_count}]` for College, Company and Community, by `org_type` |
| `enablers_mentors_count` | `[{role__title, role_count}]`: Mentor and Enabler role links, verified or not, by title |
| `ig_count` | the active interest groups (Django counts only these since a36b53e6) |
| `learning_circle_count` | every learning circle |

The five counts run at the same time.

### `public/gta-sandshore/`

College submission counts for one event, read from an outside site (`MULEARN_RS_GTA_RANK_URL`, by default Django's fixed URL) as a JSON object of counts. Each name loses its spaces and is lowercased; names that become equal are added together, in the order they first appear. Counts are read as Python's `int()` (`"3"` is 3, `1.9` is 1).

- A good answer is kept for 5 minutes and fetched once, however many requests arrive together.
- When the site fails, or sends something that is not an object of counts, the last good answer is served and the site is tried again a minute later.
- With no good answer since start-up, the answer is the 500 envelope, also kept for a minute.

Django called the site and rewrote a file on every request, and answered 500 when the file was missing or half-written (W1-B19, [ADR 0027](../../adr/0027-four-little-used-public-routes-kept.md)).

### `public/list-ig/`

The names of groups with `status = 'active'`, by name, then `id`.

### People on IG pages

`leads` and `thinktank` are JSON text in the group row. Each is shown as Django's `_resolve_muid_list` leaves it, without emails:

- empty or missing: `""` or `null`; text that is not JSON: the text;
- a value that is not a list, or a list where no object has a `muid`: the value, with `email` removed from its objects;
- otherwise each object becomes `{muid, full_name, profile_pic, socials}` for a known μID, or `{muid, full_name: null, profile_pic: null}` for an unknown one; other items stay as they are;
- a list or object used as a `muid` makes Django's lookup fail, and the text is shown as it is stored.

A μID names a user only when it equals the stored μID exactly; the collation would also match other cases and accents. `socials` holds the nine fields `github, facebook, instagram, linkedin, dribble, behance, stackoverflow, medium, hackerrank` (`null` without a socials row; the newest row where a user has several).

`mentors` are the active MENTOR links of the group, in the order they were linked: `{muid, full_name, profile_pic, company, socials}`. `company` is the organisation of the mentor's approved application (the newest, if there are several), else their first company link by id; `null` without an approved application. The legacy `mentors` column is not read.

`impact_projects` are `{id, ig_id, title, image, description, team, links, created_by, updated_by, created_at, updated_at}`, oldest first. `image` is the legacy file `impact_project/image/<id>.png` or `null`; `team` is `[{muid, name, avatar, is_lead}]` by user id; `links` is `[{label, url}]` in the order they were added; `created_by` and `updated_by` are full names.

### `public/ig/list/`

Active groups by name, then `id`: `{id, name, leads, mentors, thinktank, impact_projects}` as above. Each kind of row is one query for the whole list.

### `public/ig/{pk}/`

One group with `status = 'active'`; otherwise 400 `Interest Group Not Found`. Fields in Django's order:

`id, name, resource, about, prerequisites, career_opportunities, top_blogs, people_to_follow, leads, mentors, thinktank, office_hours, icon_media_id, cover_media_id, icon_image, cover_image, code, category, status, members, media_content_links, is_sponsored, sponsor_company_name, sponsor_company_logo, community_partners, updated_by, updated_at, created_by, created_at, impact_projects`.

- `prerequisites`, `career_opportunities`, `top_blogs` and `people_to_follow` are parsed when they hold JSON, otherwise shown as stored.
- Images follow [the media rules](../platform/media.md): the first attached asset per role, else the legacy file.
- `members` counts active LEARNER links.
- `media_content_links` are the sessions linked to the group that are not deleted and dated today or later (UTC), by date: `{id, media_content_id, content_type, title, date, link, status}` with `status` `ongoing` today and `upcoming` after.
- `is_sponsored` is true when `sponsor_status` is `approved` and a sponsor company is set; the company's `name` and `logo` are shown only then.
- `community_partners` are `{id, name, logo_key, description, linkedin, github, website, instagram}` in the order they were linked.
- Timestamps are DRF's ISO form with `Z`.

### `public/jobs/`

Postings with `status` Active, not deleted, of a `verified` company, and not past `expires_at` (Django's daily task closes a posting once `expires_at < now`; until then Django still listed it). The rule is `platform::jobs`; the learner home counts the same postings ([profile/home.md](../profile/home.md)). Paged with `pageIndex` and `perPage`; `search` matches title, location, job type or company name; `sortBy` takes `title` or `created_at` (a leading `-` for descending), then `id`. Without `sortBy`: newest first, then `id`.

Each posting, in Django's key order: `id, company_name, company_logo, title, experience, job_description, location, salary_range, job_type, status, duration_value, duration_unit, hourly_rate, deliverables, stipend, certificate_provided, rules, eligibility, created_at, created_by_name, rejection_reason, approved_at, approved_by_name, expires_at`. `hourly_rate` is a string with two decimals; `deliverables` is the stored JSON; `rejection_reason` is always `null` (W4-COM-4); `rules` are `[{id, rule_type, rule_value}]` in the order they were added.

`eligibility` is `null` unless a valid token is sent (a refused one is treated as no token, as Django's `is_logged_in`). For a logged-in viewer it is `{eligible, rules: [{rule_type, rule_value, met, message}]}`:

| Rule | Met when | Message when not met |
|---|---|---|
| `min_karma` | wallet karma ≥ value | `Insufficient Karma. Minimum {value} required.` |
| `max_karma` | wallet karma ≤ value | `Exceeds Karma limit. Maximum {value} allowed.` |
| `min_level` | level order ≥ value | `Insufficient Level. Minimum Level {value} required.` |
| `max_level` | level order ≤ value | `Exceeds Level limit. Maximum Level {value} allowed.` |
| `skill` | the viewer has progress in the skill | `Requires the '{skill name, else value}' skill.` |
| any other (`degree`, ...) | always | none |

Karma is 0 without a wallet and the level 0 without one. Values are read as Python's `int()` does; a value that is not an integer is not met. `eligible` is true when every rule is met (also when there are none).

### `dashboard/coupon/verify-coupon/`

Checks that a coupon code exists in `user_coupon_link`, matched as the column's collation matches (case ignored). The body is JSON or form-encoded; `code` is its value (the last one in a form).

| Case | Answer |
|---|---|
| no `code`, or a falsy one (`""`, `0`, `null`), or a body that is not an object | 400 `Coupon code is required` (Django answered 500 for a body that is not an object) |
| a code no row has, or a list or object | 400 `Coupon is invalid` |
| a known code | 200 `{"discount_type":"percentage","discount_value":100,"ticket":["bb3a795e-060d-4f6d-9bc7-107632589c35"]}`, outside the envelope, as Django (W1-B20, [ADR 0027](../../adr/0027-four-little-used-public-routes-kept.md)) |

Each client may make 10 requests a minute, every answer counted; each code may be tried 10 times a minute whoever asks (case ignored). Both answer DRF's 429 text with `Retry-After` (W1-B32).

### `public/campus-details/{college_code}/`

A college's public page, found by its code among College organisations; any other code is 400 `College not found`. Members are the users with a verified link to the college. 60 requests a minute per client (DRF's throttle text and `Retry-After`), every answer counted; the client is the address the trusted proxy recorded (W1-B31).

`campus_details`, in this key order:

| Key | Value |
|---|---|
| `org_id`, `college_name`, `campus_code` | the college's id, title and code |
| `campus_zone` | the zone of the college's district; the key is left out when the college has no district or the district no zone, as DRF does |
| `total_karma`, `total_members`, `active_members` | the members' wallet karma; the members; members whose karma changed in the last 30 days |
| `rank` | 1 + the colleges ahead on the cached karma totals (an older college wins a tie); `null` when the college's cached member count is 0. The totals are refreshed every 15 minutes by Django's scheduler |
| `social_links` | `[{id, platform, url}]`, oldest first |
| `campus_lead` | `{user_id, full_name, muid, profile_pic, role}` of the first member (by role link) with a Campus Lead role link, or `null` |
| `execom` | `[{id, user_id, full_name, muid, profile_pic, role_title, ig_name}]`: members' execom role links by link id; `ig_name` is the IG code in a `"{ig} CampusIGLead"` or `"{ig} CampusIGCoLead"` title, otherwise `null` |
| `top_10_campus_leaderboard` | `[{rank, user_id, full_name, muid, profile_pic, karma}]` |
| `active_ig_chapters` | `[{ig_chapter_id, ig_name, ig_code, lead, member_count}]`, oldest first; `lead` is `{user_id, full_name, muid}` or `null`; `member_count` counts members learning in that group now |
| `karma_by_cluster` | `{category: {total_karma, member_count}}` over active members, each under the category of the first group they joined as a learner, or `unclustered`; keys in name order |

The rest:
- `top_learners` are `[{full_name, muid, karma, profile_pic}]` of the 20 members with the most karma. Both learner lists are ordered by karma, then the older wallet, then the user id (W1-B17).
- `ig_details` are `[{ig_name, ig_code, members, total_karma}]`: each group's current members (W1-B42), each counted once with their karma; most members first, then by name.
- `lc_details` are `[{title, ig_code, ig_name, members}]`: one row per learning circle of the college with its accepted members; most members first, then by title (W1-B44).

Role links that were revoked are not shown (W1-B45). The college row is read first; the eight sections then run at the same time, about 17 queries one after another on Django.

### `public/career-lab/ongoing/` and `public/career-lab/previous/`

Hiring posts whose last date is today or later (ongoing) or before today (previous). Today is the UTC date, as on Django ([ADR 0026](../../adr/0026-days-and-months-stay-utc.md)). Paged with `pageIndex` and `perPage`.

| Parameter | Rule |
|---|---|
| `status` | `ongoing` or `previous`, added to the route's own rule (so `previous` on the ongoing route lists nothing) |
| `organization`, `role`, `location`, `duration`, `title` | contains |
| `min_vacancies`, `max_vacancies` | read as Python's `int()`; ignored when not an integer |
| `lastdate_from`, `lastdate_to`, `posted_date_from`, `posted_date_to` | `YYYY-MM-DD`; ignored when it does not parse |
| `search` | role, organization, title or location |
| `sortBy` | `lastdate`, `posted_date`, `organization`, `role` or `created_at`, then `id`. Without one: newest `posted_date` first, then `id` |

Ongoing posts have the keys `id, posted_date, role, organization, title, location, lastdate, applylink, jdlink, duration, remuneration, vacancies, created_by, created_at, updated_by, updated_at`; previous posts `id, role, organization, title, location, lastdate, remuneration, vacancies, duration, extracontent, created_by, created_at, updated_by, updated_at`. `created_by` and `updated_by` are full names; a post without a creator (or editor) leaves that key out, as DRF does.

### `public/leaderboard/top-100/`

The 100 users with the most wallet karma. Suspended users are left out, and so is anyone with a Mentor or Enabler role link, verified or not. A user without a wallet has `karma: null` and comes last. Ties are broken by user id (W1-B17). `organizations` are the titles of all the user's organisation links; `interest_groups` the groups the user is in now (W1-B42). Both are ordered by the link's id.

### `public/list-ig-top100/`

`ig_name` names the groups and can be repeated; without it the answer is `[]`. Lists the 100 users with the most approved karma from tasks of those groups, suspended users included, as on Django. Ties are broken by user id. `ig_karma` is an integer. `igs` lists the groups the user is in now (W1-B42).

### `top100/leaderboard/`

The TOP100 programme board: everyone with an approved `#thc-realworld-problem-proposal` log, ranked by the approved karma of their `TOP100` tasks. Ties are broken by the newest log, then by user id.

- `org`, `dis` and `state` come from the user's first College, School or Company link, with that organisation's district and state. Without such a link, `org` is the first Community link, and `dis` and `state` are the user's own.
- `total_karma` is a float (`1200.0`), as DRF writes MySQL's decimal sum.
- `time_` is the newest of those logs, written like Python's `isoformat()` of a naive datetime, without a zone.
- `profile_pic` is the picture URL when the file exists, otherwise `null`.

Django's SQL fails under MySQL's default `ONLY_FULL_GROUP_BY`, so on such a server every cache miss answered 500 (W1-B18). Rust's SQL picks each user's first link by link id ([ADR 0027](../../adr/0027-four-little-used-public-routes-kept.md)).

### `public/list/levels/`

Levels by `level_order`, then `id`. Each has `name` and `tasks`; a task is listed when it has a level, is open (`active`) and is not deleted. Tasks within a level are ordered by `id`. Each task is:

```json
{"task_name": "...", "discord_link": "...", "hashtag": "#...", "active": true, "completed": false,
 "karma": 50, "task_description": "...",
 "interest_group": {"id": "...", "name": "..."},
 "submission_channel": {"id": "...", "name": "...", "discord_id": "..."}}
```

A task with no group or channel has `null` in each of that object's fields. `completed` is always `false`.

### `public/profile-pic/{muid}/`

Finds the user by μID (the first by id, as Django's `.first()`). An unknown μID is 400 `User not found`. The answer is the profile picture URL when the file exists, otherwise `null`. The picture is shown for private profiles too ([ADR 0033](../../adr/0033-private-profiles-on-public-reads.md)).

### `public/beat-test-count/`

Reads the counter Django's Celery beat adds 1 to every minute (`beat_test_count` in Django's cache). A missing counter, or a cache that cannot be read, answers `{count: 0}`. Ported in wave 4d ([ADR 0027](../../adr/0027-four-little-used-public-routes-kept.md), amended).

### Media uploads (`media/`, wave 5)

The three `media/` routes exist only when the five `MEDIA_*` settings are set ([configuration](../../architecture/configuration.md)); otherwise they are the API's JSON `404` and the server logs one warning at startup. Code: `crates/site/src/media/`, on `platform::media_grants` (ids, storage keys, grants) and `platform::media_worker` (quota, the worker's PUT).

- **`uploads/`.** Body `{purpose, target_id?, content_type, size_bytes}` or `{purpose, target_id?, files: [...]}`, JSON or form. The purposes are `ig_cover`, `ig_icon` and `user_cover` (`platform::media_attach::PURPOSES`). Django's texts: `Unknown purpose`, `Invalid target_id`, `You do not have permission to upload this image` (403), `At least one file is required`, too many files, the allowed types, the size limit (`File 1: larger than 5.0 MB`). Then, in one transaction: lock the caller's row, check the quota (W5-MDA-5), write one `PENDING` `media_asset` per file (expires in 15 minutes) and sign each grant (ES256, 5 minutes). A one-file body also gets the first upload's fields at the top level, as Django's.
- **`internal/uploads/{upload_id}/complete/`.** The worker reports a stored image. The body must match the upload (`media_id`, `storage_key`), be `image/webp`, fit the purpose's size and dimensions, and arrive before the upload expires (W5-MDA-3, -4). The row is locked by `upload_id` and moves to `READY` (24 hours to attach). A repeat for a `READY` or `ATTACHED` upload changes nothing. Refusals are 409 with Django's texts; unknown is 404; a wrong key is DRF's 403. Upload and media ids match exactly (the column's collation would also match other cases; Django's lookup did); `resolve/` likewise.
- **`internal/{media_id}/resolve/`.** An `ATTACHED`, public asset's storage details, for the worker's public image route; anything else is 404.

### `/muback-media/{*path}`

Serves files under `MULEARN_RS_MEDIA_ROOT` with dev's headers (`utils/media_serving.py`): `X-Content-Type-Options: nosniff`; the sandbox CSP except on PDFs; `Content-Disposition: attachment` for types that are neither an image nor a PDF (an inline name otherwise); Content-Type guessed from the name (Python's `mimetypes` table); Last-Modified, Content-Length, Content-Encoding; `If-Modified-Since` answers 304 under the name-based policy. The file is streamed. Only regular files inside the media root are served (W5-MDA-1); everything else is the JSON `404` `Not found`. Code: `platform::media::serve`.

## Roles

None of these routes checks a role. `global-count` counts Mentor and Enabler role links, verified or not, as Django does. `leaderboard/top-100/` leaves out anyone with such a link. `campus-details` shows members' Campus Lead and execom role links. `enablers/` lists holders of a verified, active `Enabler` link.

`media/uploads/` needs a login. An IG image with a target needs `ig.edit` for that group (Admins, IG Lead, the group's own `{code} IGLead`); without a target, `ig.create` or `ig.request` everywhere (Admins, IG Leads, Company). `user_cover` is the caller's own: no target, or the caller's id. The `media/internal/` routes take the worker's key instead of a login; an empty key setting refuses everyone.

## Data

Reads `system_setting`, `user`, `organization`, `user_role_link`, `role`, `interest_group`, `learning_circle`, `level`, `task_list` and `channel`; for the IG pages also `user_ig_link`, `socials`, `mentor_application`, `user_organization_link`, `impact_project`, `impact_project_user_link`, `impact_project_link`, `media_attachment`, `media_asset`, `ig_media_content_link`, `media_content`, `ig_community_partner_link`, `community_partner` and `company`; for jobs `company_jobs`, `company_job_rules`, `wallet`, `user_lvl_link`, `user_skill_progress` and `skill`; for the career lab `hiring`; for the external card and the enablers list `user_settings`; for the coupon check `user_coupon_link`; for the campus page `campus_social_link`, `campus_ig_chapter`, `user_circle_link`, `district` and `zone`; for the boards `karma_activity_log`, `district`, `zone` and `state`; and the media directory. `gta-sandshore` calls one outside URL. The media routes read and write `media_asset` (`uploads/` inserts `PENDING` rows; `complete/` sets `READY`) and lock the caller's `user` row; `resolve/` reads `media_asset` and `media_attachment`. Nothing else writes.

## Caching and freshness

| Route | Cache |
|---|---|
| `app/version/` | none |
| `public/global-count/` | 5 minutes, all five counts built together, one build at a time (Django's `CACHE_TTL`). Django also refreshes parts of its copy when its models are saved; Rust's copy can lag by up to 5 minutes |
| `public/list-ig/` | none |
| `public/ig/list/` | 10 minutes, one build at a time. Django keys its copy on the IG list version, which only learner-link changes bump; nothing in this list depends on learners, so Rust holds it for the same 10 minutes without reading the version. Lead, mentor and project changes show within 10 minutes, as on Django |
| `public/gta-sandshore/` | 5 minutes in memory, one fetch at a time; on failure the last good answer for a minute (ADR 0027) |
| `public/ig/{pk}/` | none |
| `public/jobs/` | none |
| `dashboard/coupon/verify-coupon/` | none; the limits' counters are in memory, per process |
| `public/campus-details/{college_code}/` | none; the rank reads totals Django's scheduler refreshes every 15 minutes |
| `public/career-lab/*` | none |
| `public/external/user/` | none; the limit's counters are in memory, per process |
| `public/enablers/` | none: a profile made private leaves the list at once. The limit's counters are in memory, per process |
| `public/leaderboard/top-100/` | 5 minutes, one build at a time (W1-B25), as Django's |
| `public/list-ig-top100/` | 60 s per set of group names (sorted, repeats dropped), at most 256 sets. Django had no cache (W1-B43) |
| `top100/leaderboard/` | 10 minutes, one build at a time, as Django's |
| `public/list/levels/` | 60 s, the same catalogue the profile's `get-user-levels/` uses ([ADR 0016](../../adr/0016-sixty-second-freshness.md)) |
| `public/profile-pic/{muid}/` | none |

## Changes from Django

| Bug | Change |
|---|---|
| W1-B36 | `list/levels/` no longer lists deleted tasks still marked open, and orders tasks by `id`. Django dropped deleted tasks too at dev beb30fd0 (`common_views.py:820`) |
| W1-B37 | `list-ig/`, `ig/list/` and the two `global-count` lists have an order |
| W1-B15 | `ig/{pk}/` reads mentors, socials and companies with one query each instead of one per mentor, and no longer loads every membership row |
| W1-B40 | IG pages order projects, team, links, mentors, partners and same-day sessions |
| W1-B12 | `jobs/` leaves out postings past `expires_at` |
| W1-B13 | `jobs/` loads rules and the viewer's karma, level and skills once per page instead of about four queries per posting |
| W1-B41 | `jobs/` treats a karma or level rule that is not an integer as not met instead of answering 500, and orders postings and rules |
| W4-COM-4 | `jobs/` answers `rejection_reason: null`: the field held the owner's internal revision note. The company crate renders its own lists with `site::jobs::render` and shows the reason only there |
| W1-B14 | The career lab has a tiebreak (`id`) and reads creators and editors with joins instead of 2 queries per post |
| W1-B17 | The three boards and the campus page's learner lists break ties on the user id |
| W1-B18 | `top100/leaderboard/` runs under `ONLY_FULL_GROUP_BY` |
| W1-B25 | Requests that arrive while a board is being rebuilt wait for that one build instead of polling |
| W1-B42 | The boards and the external card list the groups a user is in now, not the ones they left; the campus page counts only current members of each group, once each |
| W1-B24 | The external card's limit cannot answer 500 |
| W1-B31, W1-B34 | Security fixes on the external card and the campus page (ADR 0033 for W1-B34) |
| W1-B20 | `verify-coupon/` keeps Django's answers, the success shape outside the envelope included |
| W1-B32 | Security fix on the coupon check |
| W1-B19 | `gta-sandshore/` keeps the last good answer in memory and calls out at most once per 5 minutes; no file |
| W1-B44 | The campus page orders social links, execom, chapters and its group and circle lists, and shows same-titled learning circles apart |
| W1-B45 | The campus page leaves out revoked Campus Lead and execom role links |
| W1-B43 | `list-ig-top100/` is cached for 60 s |
| W1-B31 | `enablers/` (wave 3) takes 60 requests a minute per client; Django's had no limit |
| W5-MDA-1 | Security fix on the media file route: only regular files inside the media root are served, anything else is the JSON `404` |
| W5-MDA-2 | A `media/` body that is not a JSON object reads as an empty one (Django answered 500) |
| W5-MDA-3 | `complete/` refuses an expired `PENDING` upload |
| W5-MDA-4 | `complete/` refuses a `size_bytes` beyond the column like any bad size |
| W5-MDA-5 | `uploads/` allows at most 20 unexpired `PENDING` or `READY` uploads per user, counted under the user's row lock; the refusal is `Too many unfinished uploads. Please wait a few minutes and try again` |

Other wave 5 differences, not bugs: without the media settings the `media/` routes are a JSON `404` (Django had no such state); the file route's `404` is JSON, not Django's HTML page; it answers GET and HEAD only; `..` is always refused (Django's `normpath` resolved it inside the root). The `user_cover` purpose is new (ADR 0015); its 2000-pixel limit matches the IG cover.

## Tests

`crates/server/tests/api/site_beat.rs`: the counter read from Django's cache, and 0 without it.

`crates/server/tests/api/site_reads.rs`: app version keys and case, counts against SQL and the cache, active IG names, levels against SQL (W1-B36), pictures present, absent and unknown μID, GTA Sandshore through the fake upstream. `gta.rs` unit tests drive a fake site: a fresh answer, the last good one while the site fails, recovery, no answer before the first good one, and one fetch for many requests.

`crates/server/tests/api/site_igs.rs`: the IG list's order, keys, mentor and project counts, leads and think tank against SQL (including an unknown μID), no emails, the cached copy; the detail's field order, JSON columns, sponsor, members, mentor companies, sessions and partners against SQL, images (attached, unfinished), not found and inactive; a project's team order, avatars, links and image. Unit tests and a property test (`people.rs`) cover the leads rules and that no email is ever shown.

`crates/server/tests/api/site_careers.rs`: both lists against SQL, key order, filters, search, sort, and a post without a creator (keys left out).

`crates/server/tests/api/site_boards.rs`: each board against SQL written apart from the route's: order, keys, karma, current groups and organisations; the IG board's empty answer and the cached copy for the same names in another order; the TOP100 board's float karma, `time_` format, picture and organisation.

`crates/server/tests/api/site_external.rs`: the card against SQL (keys, karma, picture, current groups, organisations), no or empty `muid`, unknown, private and suspended users; the limit's 101st request, its text and `Retry-After`, spoofed first entries sharing one count, another client counted apart.

`crates/server/tests/api/site_campus.rs`: every section of one college against SQL written apart from the route's (totals, rank, social links, learner lists, groups, circles, chapters, clusters), the key order, an added Campus Lead and execom member, a revoked link left out, an unknown code; the limit's 61st request and another client counted apart.

`crates/server/tests/api/site_coupon.rs`: every 400, the exact success bytes for an added code, a form body's last value matched ignoring case, GET refused; the 11th request from one client and the 11th try of one code from many clients.

`crates/server/tests/api/site_enablers.rs`: the seeded list against SQL written apart from the route's (order, count, keys, paging, the default page size); for throwaway accounts the exact body (picture and `null`), unverified, revoked, private, settings-less, suspended, Lead Enabler and Mentor accounts left out, a doubled link listed once, search by name and μID (a private μID not revealed), every sort, the id tie-break, paging, and a profile made private leaving at once; the 61st request from one client and another client counted apart.

`crates/server/tests/api/site_jobs.rs`: listed postings against SQL (expired ones left out), key order, paging, search, every sort, and for an added posting the full eligibility answer (karma met and not met, a non-integer level rule, a missing skill by name, an other rule), anonymous and refused-token viewers. `jobs/eligibility.rs` has unit tests and property tests (eligible exactly when every rule is met; non-integer values never met).

`crates/server/tests/api/media/`: `uploads.rs` (grants verified against the generated test key, key order, every refusal text, the upload rules per purpose, the quota, the user lock and a suspended caller), `internal.rs` (complete once and again, every 403, 404 and 409, expired, oversized and non-object bodies, `DELETING`; resolve with exact ids), `files.rs` (the header matrix, 304, HEAD, and traversal: `..`, `%2e%2e`, absolute, a symlink out, a directory, a missing file, `%00`), `covers.rs` (covers through a fake worker), `off.rs` (the `media/` routes absent without the settings). Unit tests: `site/src/media/internal_tests.rs`, `platform/src/media_grants_tests.rs` (the worker's own test vector, byte for byte), `media_worker_tests.rs`, `media/serve_tests.rs`, `media_attach_tests.rs`, `config_media.rs`.
