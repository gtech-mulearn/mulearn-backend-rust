# Site: public site reads (`crates/site`)

The site module serves the reads behind the public μLearn website and the mobile app's start-up check. Every route is public.

## Routes

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `app/version/` | public | `mobile_app/views.py::AppVersionAPI` | `{android: {min_version, latest_version, store_url}, ios: {...}}` |
| GET | `public/global-count/` | public | `common_views.py::GlobalCountAPI` | landing page counters, below |
| GET | `public/list-ig/` | public | `ListIGAPI` | `[{name}]` of the active interest groups |
| GET | `public/ig/list/` | public | `dash_ig_view.py::PublicInterestGroupListApi` | `{interestGroups: [{id, name, leads, mentors, thinktank, impact_projects}]}` |
| GET | `public/ig/{pk}/` | public | `IGDetailAPI` | `{interestGroup: {...}}`, one active group's page |
| GET | `public/jobs/` | public; a login adds eligibility | `job_views.py::PublicJobAPI` | `{data, pagination}` of open job postings |
| GET | `public/list/levels/` | public | `ListAllLevelInfo` | `[{name, tasks}]`, every level with its open tasks |
| GET | `public/profile-pic/{muid}/` | public | `UserProfilePicAPI` | `{image}`: the picture URL, or `null` |

## Behaviour

### `app/version/`

Reads the six `system_setting` rows `app_{android,ios}_{min_version,latest_version,store_url}` by primary key. A missing row is `""`. Keys match exactly: the column's collation would also return `APP_IOS_STORE_URL`, which Django's dictionary lookup does not use, and neither does Rust. Read on every request, so an Admin's change shows at once.

### `public/global-count/`

| Key | Value |
|---|---|
| `members` | every user |
| `org_type_counts` | `[{org_type, org_count}]` for College, Company and Community, by `org_type` |
| `enablers_mentors_count` | `[{role__title, role_count}]`: Mentor and Enabler role links, verified or not, by title |
| `ig_count` | every interest group |
| `learning_circle_count` | every learning circle |

The five counts run at the same time.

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

Postings with `status` Active, not deleted, of a `verified` company, and not past `expires_at` (Django's daily task closes a posting once `expires_at < now`; until then Django still listed it). Paged with `pageIndex` and `perPage`; `search` matches title, location, job type or company name; `sortBy` takes `title` or `created_at` (a leading `-` for descending), then `id`. Without `sortBy`: newest first, then `id`.

Each posting, in Django's key order: `id, company_name, company_logo, title, experience, job_description, location, salary_range, job_type, status, duration_value, duration_unit, hourly_rate, deliverables, stipend, certificate_provided, rules, eligibility, created_at, created_by_name, rejection_reason, approved_at, approved_by_name, expires_at`. `hourly_rate` is a string with two decimals; `deliverables` is the stored JSON; `rules` are `[{id, rule_type, rule_value}]` in the order they were added.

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

## Roles

None of these routes checks a role. `global-count` counts Mentor and Enabler role links, verified or not, as Django does.

## Data

Reads `system_setting`, `user`, `organization`, `user_role_link`, `role`, `interest_group`, `learning_circle`, `level`, `task_list` and `channel`; for the IG pages also `user_ig_link`, `socials`, `mentor_application`, `user_organization_link`, `impact_project`, `impact_project_user_link`, `impact_project_link`, `media_attachment`, `media_asset`, `ig_media_content_link`, `media_content`, `ig_community_partner_link`, `community_partner` and `company`; for jobs `company_jobs`, `company_job_rules`, `wallet`, `user_lvl_link`, `user_skill_progress` and `skill`; and the media directory. Writes nothing.

## Caching and freshness

| Route | Cache |
|---|---|
| `app/version/` | none |
| `public/global-count/` | 5 minutes, all five counts built together, one build at a time (Django's `CACHE_TTL`). Django also refreshes parts of its copy when its models are saved; Rust's copy can lag by up to 5 minutes |
| `public/list-ig/` | none |
| `public/ig/list/` | 10 minutes, one build at a time. Django keys its copy on the IG list version, which only learner-link changes bump; nothing in this list depends on learners, so Rust holds it for the same 10 minutes without reading the version. Lead, mentor and project changes show within 10 minutes, as on Django |
| `public/ig/{pk}/` | none |
| `public/jobs/` | none |
| `public/list/levels/` | 60 s, the same catalogue the profile's `get-user-levels/` uses ([ADR 0016](../../adr/0016-sixty-second-freshness.md)) |
| `public/profile-pic/{muid}/` | none |

## Changes from Django

| Bug | Change |
|---|---|
| W1-B36 | `list/levels/` no longer lists deleted tasks still marked open, and orders tasks by `id` |
| W1-B37 | `list-ig/`, `ig/list/` and the two `global-count` lists have an order |
| W1-B15 | `ig/{pk}/` reads mentors, socials and companies with one query each instead of one per mentor, and no longer loads every membership row |
| W1-B40 | IG pages order projects, team, links, mentors, partners and same-day sessions |
| W1-B12 | `jobs/` leaves out postings past `expires_at` |
| W1-B13 | `jobs/` loads rules and the viewer's karma, level and skills once per page instead of about four queries per posting |
| W1-B41 | `jobs/` treats a karma or level rule that is not an integer as not met instead of answering 500, and orders postings and rules |

## Tests

`crates/server/tests/api/site_reads.rs`: app version keys and case, counts against SQL and the cache, active IG names, levels against SQL (W1-B36), pictures present, absent and unknown μID.

`crates/server/tests/api/site_igs.rs`: the IG list's order, keys, mentor and project counts, leads and think tank against SQL (including an unknown μID), no emails, the cached copy; the detail's field order, JSON columns, sponsor, members, mentor companies, sessions and partners against SQL, images (attached, unfinished), not found and inactive; a project's team order, avatars, links and image. Unit tests and a property test (`people.rs`) cover the leads rules and that no email is ever shown.

`crates/server/tests/api/site_jobs.rs`: listed postings against SQL (expired ones left out), key order, paging, search, every sort, and for an added posting the full eligibility answer (karma met and not met, a non-integer level rule, a missing skill by name, an other rule), anonymous and refused-token viewers. `jobs/eligibility.rs` has unit tests and property tests (eligible exactly when every rule is met; non-integer values never met).
