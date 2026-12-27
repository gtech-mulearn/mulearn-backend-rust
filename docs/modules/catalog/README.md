# Catalog: reference data (`crates/catalog`)

The catalog module serves the reference lists the dashboard and the public site use to fill dropdowns (countries, states, zones, districts, colleges and departments), the college list with its figures, and the route a user calls to change their college. It also serves the location admin pages, the community partners shown on the interest-group pages, the skills, event categories and task channels admins keep, and two feature settings (the grit meter flag and the mobile app versions).

## Routes

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `dashboard/location/countries/list/` | public | `location_views.py::CountryListApi` | `[{id, name}]` |
| GET | `dashboard/location/states/list/` | public | `StateListApi` | `[{id, name}]` |
| GET | `dashboard/location/zones/list/` | public | `ZoneListApi` | `[{id, name}]` |
| GET | `public/list/country/` | public | `common_views.py::LcCountryAPI` | `{countries: [{id, name}]}` |
| GET | `public/list/state/?country_id=` | public | `LcStateAPI` | `{states: [{id, name}]}` |
| GET | `public/list/district/?state_id=` | public | `LcDistrictAPI` | `{districts: [{id, name}]}`: the districts of the state's zones |
| GET | `public/list/college/?district_id=` | public | `LcCollegeAPI` | `{colleges: [{id, title}], departments: [{id, title}]}` |
| GET | `dashboard/college/` | public | `college_view.py::CollegeApi` | `{data: [college], pagination}` |
| GET | `dashboard/college/{id}/` | public | `CollegeApi` | the same, with at most the college whose row id is `{id}` |
| PATCH | `dashboard/college/change-college/` | login | `CollegeChangeAPI` | `{org_id, org_title, department_id, department_title, action, verified}` |
| GET | `dashboard/location/{level}/` | Admins | `CountryDataAPI`, `StateDataAPI`, `ZoneDataAPI`, `DistrictDataAPI` | `{data: [location], pagination}` |
| GET | `dashboard/location/{level}/{id}/` | Admins | the same | `{data: [location], pagination}` with at most that row |
| POST | `dashboard/location/{level}/` | Admins | the same | the saved fields (below) |
| PATCH | `dashboard/location/{level}/{id}/` | Admins | the same | the saved fields |
| DELETE | `dashboard/location/{level}/{id}/` | Admins | the same | `{}`, message "{Level} deleted successfully" |
| GET | `dashboard/community-partner/` | public | `community_partner/views.py::CommunityPartnerListCreateAPI` | `{data: [partner], pagination}` |
| GET | `dashboard/community-partner/{id}/` | public | `CommunityPartnerDetailAPI` | `partner` |
| POST | `dashboard/community-partner/` | `community_partner.create` | `CommunityPartnerListCreateAPI` | `partner` |
| PATCH | `dashboard/community-partner/{id}/` | `community_partner.edit` | `CommunityPartnerDetailAPI` | `partner` |
| DELETE | `dashboard/community-partner/{id}/` | `community_partner.delete` (a per-IG lead on a shared partner: its links to their groups only) | `CommunityPartnerDetailAPI` | `{}` |
| GET | `dashboard/skill/` | login | `skill_views.py::SkillListAPI` | `{skills: [skill], pagination: {totalRecords, currentPage, perPage, totalPages}}` |
| POST | `dashboard/skill/create/` | `catalog.create` | `SkillCreateAPI` | `skill`, message "Skill created successfully" |
| GET | `dashboard/skill/dropdown/` | login | `SkillDropdownAPI` | `[{id, name, code}]` of active skills |
| GET | `dashboard/skill/{id}/` | login | `SkillDetailAPI` | `skill` with `task_count` |
| PUT | `dashboard/skill/{id}/` | `catalog.edit` | `SkillDetailAPI` | `skill`, message "Skill updated successfully" |
| DELETE | `dashboard/skill/{id}/` | `catalog.delete` | `SkillDetailAPI` | `{}`, message "Skill '{name}' deleted successfully" |
| GET | `dashboard/skill/{id}/tasks/` | login | `SkillTasksAPI` | `[{id, title, hashtag, karma, active}]` |
| GET | `dashboard/category/` | login | `category_views.py::CategoryAPI` | `{data: [category], pagination}` |
| POST | `dashboard/category/` | `catalog.create` | `CategoryAPI` | the saved fields |
| GET | `dashboard/category/{id}/` | login | `CategoryAPI` | `category` |
| PUT, PATCH | `dashboard/category/{id}/` | `catalog.edit` | `CategoryAPI` | the saved fields |
| DELETE | `dashboard/category/{id}/` | `catalog.delete` | `CategoryAPI` | `{}`, message "Category deleted successfully" |
| GET | `dashboard/channels/` | login | `channel_views.py::ChannelCRUDAPI` | `{data: [channel], pagination}` |
| POST | `dashboard/channels/` | `catalog.create` | `ChannelCRUDAPI` | `{name, discord_id}`, message "{name} Channel created successfully" |
| PUT | `dashboard/channels/{id}/` | `catalog.edit` | `ChannelCRUDAPI` | `{}`, message "{name} Edited Successfully" |
| DELETE | `dashboard/channels/{id}/` | `catalog.delete` | `ChannelCRUDAPI` | `{}`, message "{name} Deleted Successfully" |
| GET | `dashboard/feature/grit-meter/` | login | `feature_views.py::GritMeterToggleAPI` | `{enabled}` |
| POST | `dashboard/feature/grit-meter/` | `settings.manage` | `GritMeterToggleAPI` | `{enabled}` |
| GET | `dashboard/feature/app-version/` | login | `AppVersionSettingsAPI` | `{android: {...}, ios: {...}}` |
| POST | `dashboard/feature/app-version/` | `settings.manage` | `AppVersionSettingsAPI` | the six settings, message "Mobile app versions saved." |

`{level}` is `countries`, `states`, `zones` or `districts`. Other methods answer 405 `Method "X" not allowed.`, as Django. That includes the 12 pairs Django routed but could not serve: PATCH and DELETE without an id, POST with one (W1-B2), and the 8 category and channel pairs (W4-CAT-1): PUT, PATCH and DELETE on `category/`, POST on `category/{id}/`, PUT and DELETE on `channels/`, GET and POST on `channels/{id}/`.

## Behaviour

- Every list is ordered by its name (or title), then `id`.
- The public lists filter on the query parameter named in the path. A missing or empty value matches no row, as Django's `filter(field=None)` does; departments are listed whatever the district.
- A repeated parameter uses its last value, as Django's `QueryDict.get`.
- Colleges are organisations with `org_type = 'College'`. Departments are every row of `department`. The two queries run at the same time.

### College list

- Each college is `{id, level, org, number_of_members: {member_count, no_of_members_increased}, total_karma: {total_karma_gained, total_karma_increased, increased_percentage}, no_of_lc: {lc_count, no_of_lc_increased}, no_of_alumni}`. `org` is the college's name.
- Members are users with a verified membership; alumni are verified alumni memberships of users with a Student role link; karma is the approved karma of the verified members (a member of two colleges counts in both); circles are the college's learning circles. "Increased" counts the last 30 days. `increased_percentage` is the recent share of karma times 100, a float, or the integer 0 when there is no karma.
- `search` matches the name; `sortBy=org` (or `-org`) sorts by name, then id; otherwise by id. `pageIndex` and `perPage` page as every list does.
- The figures of a page come from four set queries, whatever the page size, run one after another on one connection: a page of up to 1000 colleges holds one pool connection.

### Changing college

- The body takes `org_id` (a college, required), `department_id` (optional, may be null) and `graduation_year` (optional), as JSON or a form, with DRF's field errors in `message`, in that order.
- `graduation_year` is DRF's `RegexField(r"^[0-9]{4}\Z")`: text or a number (anything else, such as `true` or a list, gets the pattern message, as `RegexField` gives), trimmed, never null ("This field may not be null.") or blank, four ASCII digits ("This value does not match the required pattern."), then from 2000 through 2040 ("Graduation year must be between 2000 and 2040."). It follows Django PR #3494 (`fix/3490-college-graduation-year`), not yet merged when it was ported.
- The caller ends with one college membership:
  - if they already have one at the requested college, it stays, with its verified state (a verified one first, else the newest). So a department change needs no approval, and choosing the old college again cancels a pending transfer without losing the approval;
  - otherwise a new, unverified membership is added. On a move it keeps the department, graduation year and alumni flag of the newest membership, as Django's moved row did. It is a new row, so an approval of the old membership in the queue cannot land on the new college.
  - Every other college membership is removed.
- A new membership is unverified until the new campus's Campus Lead or an Admin approves it in the existing queue, and the message says so ([ADR 0028](../../adr/0028-college-change-waits-for-campus-approval.md)).
- The department changes only when `department_id` is given. A `graduation_year` goes on the kept or new membership with its alumni flag (a year before this UTC year is an alumnus's, `platform::alumni`); without one the kept membership keeps its year and a move carries the newest membership's.
- The user's row is locked for the whole change, so two changes at once leave one membership. Only the membership rows are locked besides, never the college or department rows other users share, so two users swapping colleges cannot deadlock.

### Locations (admin)

- One module serves the four levels (`locations/`): `Level` knows each level's table, parent, the ancestors it shows, the columns `search` matches, its `sortBy` keys and the columns that refer to it. Each level's SQL is built once from that, and no name in it comes from a request.
- A list row is `{label, value, ...ancestors, created_at, updated_at, created_by, updated_by}`: `label` is the name, `value` the id, the ancestors' names top first (a district shows `country`, `state`, `zone`), and the two users' full names.
- `search` matches the name, the creator's and the last editor's full names, and the ancestors Django searched: a state its country, a zone its state and country, a district its zone and state (not its country, as Django). `sortBy` takes `label`, each shown ancestor, `created_by`, `created_at`, `updated_by` and `updated_at`, with `-` for descending; an unknown key is ignored. Without `sortBy` the list is by id, as Django's paginator orders it. `pageIndex` and `perPage` page as every list does.
- `GET {level}/{id}/` answers the list shape with that row, or with no row and `totalPages` 0 for an unknown id, as Django's `_single_record_response`.
- POST and PATCH take JSON or a form; a body that is not an object gets DRF's 400 (W1-B4). `label` is required on POST, trimmed, at most 75 characters. Below countries the parent level's field (`country`, `state` or `zone`) is the parent's id, required on POST, with DRF's `PrimaryKeyRelatedField` messages (`platform::form::primary_key_field`: null, empty form value, boolean, unknown id). A country's name must be unused, ignoring case and accents as MySQL's collation compares (W1-B47). Failed fields answer 400 with `general: [{field: [message]}]`, the `general_message=serializer.errors` shape, label first.
- PATCH changes only the fields given; `{}` saves nothing new but the editor and time.
- `created_by` is the caller on POST and never changes; `updated_by` is the caller on every write. Neither is read from the body (W1-B5). The answer is the create/edit serializer's fields: `{label, updated_by, created_by}` for a country, `{label, <parent>, created_by, updated_by}` below, users as ids.
- An unknown id on PATCH or DELETE is 400 "{Level} not found" (W1-B3).
- DELETE locks the row, counts every row that refers to it, and refuses with 400 "This district is in use (organizations: 12, users: 340) and cannot be deleted." while any does ([ADR 0023](../../adr/0023-location-delete-refused-while-in-use.md)). The counted columns are those with a foreign key to the level and `company`'s `country_id`, `state_id` and `district_id`, which have none.
- After a write commits, this instance's dropdowns are dropped (a build already running when the write committed is not kept) and Django's three cached copies (`location_countries_list`, `location_states_list`, `location_zones_list`) are deleted, best effort (W1-B7). Other Rust instances refresh within 60 s.
- Each write runs in one transaction on one connection:
  - an edit or delete locks its row first;
  - the parent a create or edit names stays locked (`FOR SHARE`) until the commit, so a delete of that parent waits, then refuses because the new row uses it, or, if it went first, the write answers "Invalid pk";
  - a country create or edit first locks every country row, in id order, so two writes cannot both pass the name check. The table has no unique index; the lock covers Rust's writes, not Django's.

### Community partners

- A partner is `{id, name, logo_key, description, linkedin, github, website, instagram, interest_groups: [{id, name, code}], created_at, updated_at}`, its groups ordered by id. One query reads the groups of every partner on a page.
- The list is ordered by name, then id (W1-B48). `sortBy` takes `name` and `created_at`, with `-` for descending; an unknown key keeps that order. `search` matches the name, ignoring case and accents as MySQL compares. `ig_id` keeps the partners linked to that group; its last value counts and an empty one is no filter. `pageIndex` and `perPage` page as every list does.
- An unknown id answers 400 "Community partner not found."; a write looks the partner up before it reads the body, as Django.
- POST and PATCH take JSON or a form, with DRF's field errors beside `general: ["Invalid data."]`. `name` is required on POST, trimmed, at most 150 characters; `logo_key` and the four links at most 255 and may be blank or null; `description` has no limit. `linkedin`, `github`, `website` and `instagram` must be `http` or `https` links when not blank (W1-B30); a link stored before this rule may be sent back unchanged, because the dashboard sends every field on an edit. PATCH changes only the fields sent.
- `interest_groups` is a list of group ids: each must exist, compared exactly ("Unknown interest group id(s): a, b."); a repeated id counts once; `null` or `[]` clears the links. When it is sent, the partner's links become exactly those groups: the others are removed, the missing ones added, and links that stay keep their row (W1-B23).
- Each write runs in one transaction. An edit or delete locks the partner row and its links first (`FOR UPDATE`); the groups a body names stay locked (`FOR SHARE`) until the commit. So two edits of one partner run one after the other, and each answers the partner as it saved it.
- `created_by` is the caller on POST; `updated_by` and `updated_at` change on every edit. A delete takes the links with it.
- After a write commits, Django's IG-list version (`ig:list:version`) is bumped, best effort, because Django's dashboard IG list embeds each group's partners.

### Skills

- A skill is `{id, name, code, description, icon, is_active, created_at, updated_at}`; the detail adds `task_count`, the tasks linked to it.
- The list keeps Django's parameters and answer. `search` matches the name; `activeOnly=true` keeps active skills. `sortBy` takes `name` (the default), `code`, `created_at`, `updated_at` or `is_active`, with a leading `-` or `isAsc` other than `true` for descending; another key sorts by name. Ties go by id. `pageIndex` and `perPage` (1 to 1000, default 10) page as every list does; a page past the end is empty.
- The dropdown lists the active skills by name, then id.
- `{id}/tasks/` lists the skill's tasks by title, then id.
- An unknown id is 404 "Not found.", as Django's `get_object_or_404` answers once DRF turns the `Http404` into
  `NotFound` (the 2026-12-25 parity run: the model's own "No Skill matches the given query." never reaches the client).
- POST and PUT take JSON or a form. `name` (75 characters) and `code` (20) are required, trimmed; `description` and `icon` (100) may be blank; `is_active` is DRF's boolean (true when a create leaves it out; a form edit without it saves false, as DRF reads a missing checkbox). The code is stored upper-case. A name or code another skill has is Django's sentence. Errors answer 400 with the general line "Validation error" and the field errors in `response`.
- A delete is refused while tasks, projects, job rules or achievement rules use the skill: 400 "This skill is in use (tasks: 3, projects: 1) and cannot be deleted. Deactivate it instead." (W4-CAT-4).
- Each write runs in one transaction with its audit row; an edit or delete locks the skill first. A name or code taken by a write running at the same moment is the same 400 (W4-CAT-6). After the commit this instance's dropdown is dropped.

### Categories

- A category is `{id, created_by, updated_by, name, description, entity_id, entity_type, updated_at, created_at}`, users as full names in the list and detail.
- The list is by id; `search` matches the name; `pageIndex` and `perPage` page as every list does. An unknown id is 400 "Invalid Category id".
- POST, PUT and PATCH take JSON or a form. `name` (255) and `entity_id` (36) are required on POST and PUT, `entity_type` must be `event` (DRF's "is not a valid choice."), `description` may be blank or null. PATCH changes only the fields sent. Errors answer 400 with the serializer's field map as the general message. The answer is the saved fields.
- A delete is refused while an event uses the category (W4-CAT-5). `entity_id` is stored as sent and read by nothing, as in Django; names are not unique.
- Each write runs in one transaction with its audit row; an edit or delete locks the row first.

### Channels

- A channel is `{id, created_by, updated_by, name, discord_id, updated_at, created_at}`, users as full names. The list is by id; `search` matches the id, the name and the Discord id; `pageIndex` and `perPage` page as every list does.
- POST and PUT take JSON or a form. `name` (unique) and `discord_id` are required on POST; PUT changes only the fields sent. `discord_id` must be a Discord channel id, 17 to 20 digits: "Must be a Discord channel id: 17 to 20 digits." (W4-CAT-3). A taken name is "channel with this name already exists.", also when two creates race. Create errors are in `message.general`, edit errors in `message`, as Django. An unknown id is 400 "Invalid channels id".
- A delete is refused while a task uses the channel, with the count (W4-CAT-2).
- Each write runs in one transaction with its audit row; an edit or delete locks the row first. The Discord bot inserts channel rows too; nothing here caches them.

### Feature settings

- The grit meter is on when `grit_meter_enabled` has no row, or its value is `true` in any case. POST takes JSON `{enabled}` with a boolean, else 400 "Invalid request body. 'enabled' (boolean) is required."; the value is stored exactly `true` or `false`, and the message says "Grit Meter system has been successfully enabled." or "… disabled.".
- The app versions are six `system_setting` rows, `app_{android,ios}_{latest_version,min_version,store_url}`; a missing row or an unset value is `""`. POST takes `{android: {...}, ios: {...}}` with any of the three fields per platform and checks them as Django's `validate_update` does: versions are dotted numbers, the minimum may not pass the latest (including the stored values), a store URL is an `http` or `https` link as Django's `URLValidator` reads one (without its punycode retry). Refusals keep Django's general line and per-field map.
- Each save gives its keys a row, locks them in key order and checks again against what they hold, writes the values with `INSERT … ON DUPLICATE KEY UPDATE`, and commits one audit row per changed value, old and new (W4-CAT-8). After an app version save commits, Django's `app:version:generation` key is deleted, so Django's cached public answer is rebuilt on its next read (Django sets a new generation; a missing one is minted on read, the same effect). Rust's public read (`site::appver`) is not cached, so it shows the new values at once.

## Roles

The location admin routes need `location.view` (GET), `location.create` (POST), `location.edit` (PATCH) or `location.delete` (DELETE), all granted to Admins (the editor's `location.manage` bundle); anyone else gets 403 "You do not have the required role to access this page." before the body is parsed. The other lists are public; a token, good or bad, is not looked at. `change-college` needs a login, and holders of a verified, active campus role (Campus Lead, Lead Enabler, Enabler, `{code} CampusIGLead` or `{code} CampusIGCoLead`) get 400 "Your campus role belongs to your current college. Ask an Admin to change it." unless they keep a membership they already have and lose no verified one at another college. They may change their department, or cancel a pending transfer; they cannot move, complete a transfer, or pick a first college.

Community-partner reads are public. Writes need `community_partner.create`, `.edit` or `.delete` (the `community_partner.manage` bundle), checked before the body is read: Admins, Associate and "IG Lead" write any partner. A per-IG lead ("{code} IGLead") writes a partner only when every group it is linked to, before and after the change, is one they lead, and it stays linked to at least one. When a per-IG lead deletes a partner that is also linked to groups they do not lead, it is taken off their groups only: 200 "Community partner removed from your interest groups.", and the partner and its other links stay (owner, 2026-12-19). Anything else answers 400 "You can change only partners linked to interest groups you lead. Ask an Admin to make this change." ([ADR 0032](../../adr/0032-ig-leads-edit-their-own-igs-partners.md), W1-B29). The rule is in `partners/access.rs`. Campus chapter leads of an IG get no partner rights.

Skill, category and channel writes need `catalog.create`, `.edit` or `.delete` (the `catalog.manage` bundle); feature saves need `settings.manage`; all are granted to Admins, as Django's `[Admin]` checks. The check comes before the body is read: anyone else gets 403 "You do not have the required role to access this page.". Their reads need a login.

## Data

Reads `country`, `state`, `zone`, `district`, `organization`, `department`, `college`, `user_organization_link`, `user_role_link`, `role`, `learning_circle` and `karma_activity_log`; a location delete also counts `user`, `hackathon`, `user_partner` and `company`. The partner routes read `community_partner`, `ig_community_partner_link` and `interest_group`. Skill routes read `skill`, `task_list` and `task_skill_link`, and a skill delete counts `project_skill_link`, `company_job_rules` and `achievement_rule`; a category delete counts `events`, a channel delete `task_list`. `change-college` writes `user_organization_link`; the location admin routes write `country`, `state`, `zone` and `district`; the partner routes write `community_partner` and `ig_community_partner_link`; the skill, category and channel routes write `skill`, `categories` and `channel`; the feature routes write `system_setting`. Every one of these writes adds an `audit_log` row.

## Caching and freshness

The three dropdowns are cached for 60 s as ready envelope bytes, one build at a time ([ADR 0016](../../adr/0016-sixty-second-freshness.md)). A location write through Rust drops them at once on the instance that served it, and in Django's cache; other Rust instances refresh within 60 s. Django keeps its copy for 10 minutes and clears it on its own writes, so while Django still serves some location writes, Rust's answer can be up to 60 s old after one of them. The public lists, the admin lists and the partners are read on every request. A partner write bumps Django's IG-list version, so Django's IG list shows the change on its next read.

The skill dropdown is cached the same way, 60 s, and a skill write through Rust drops it on that instance; other instances, and writes through Django, show within 60 s. The skill list, categories, channels and feature settings are read on every request. An app version save deletes Django's `app:version:generation` key after the commit, best effort.

## Changes from Django

| Bug | Change |
|---|---|
| W1-B2 | Only the location method/path pairs Django could serve are routed; the 12 others answer 405, not 500 |
| W1-B3 | An unknown location id on PATCH or DELETE is 400 "{Level} not found"; Django answered 500 |
| W1-B4 | Location writes take form bodies too, and a JSON body that is not an object gets DRF's 400; Django failed on both with a 500 |
| W1-B5 | A location edit never takes `created_by` from the body |
| W1-B6 | A location in use is not deleted (ADR 0023); Django's delete cascaded into organisations and users |
| W1-B7 | After a location write, a cache outage cannot turn the committed write into a 500 |
| W1-B16 | Lists end their order with `id`; Django's public lists had no order, and its dropdowns ordered by a name that is not unique |
| W1-B21 | `sortBy=org` sorts the college list by name, then id (Django sorted by the organisation's id; an unknown key left it unordered). Internal names follow what the values are; the URLs do not change |
| W1-B22 | An unexpected fault in `change-college` is the 500 envelope; Django answered 400 "Error processing college request." |
| W1-B28 | A moved or new college membership waits for the campus to approve it; campus role holders cannot move (ADR 0028). A move is a new membership row, and a membership already at the requested college is kept |
| W1-B46 | An alumnus with two Student role links counts once |
| W1-B47 | A location name over 75 characters is a field error, not a 500; a second country of the same name (ignoring case and accents) is refused |
| W1-B23 | A partner and its links are written in one transaction; a repeated group id counts once (Django answered 500 after deleting the old links); links that stay keep their row; Django's IG list is told |
| W1-B29 | Per-IG leads write their own groups' partners ([ADR 0032](../../adr/0032-ig-leads-edit-their-own-igs-partners.md)) |
| W1-B30 | Partner links must be `http` or `https` links |
| W1-B48 | Partners of the same name keep one order: name, then id |
| W4-CAT-1 | The 8 category and channel method/path pairs Django could not serve answer 405, not 500 |
| W4-CAT-2 | A channel a task uses is not deleted; Django's cascade deleted its tasks and their logs |
| W4-CAT-3 | A channel's `discord_id` must be 17 to 20 digits |
| W4-CAT-4 | A skill used by tasks, projects, job rules or achievement rules is not deleted; the refusal suggests deactivating it |
| W4-CAT-5 | A category an event uses is not deleted; Django set the events' category to null |
| W4-CAT-6 | Two skill writes taking one name or code at once give the duplicate sentence, not a 500 |
| W4-CAT-8 | Feature saves lock, upsert and audit each changed value |
| W4-CAT-9 | Fixed (details in the confidential notes) |

## Tests

- `crates/server/tests/api/catalog_lists.rs`: each list against SQL, key order, filters, missing and repeated parameters, 405.
- `crates/server/tests/api/catalog_colleges.rs`: every college's figures against SQL written per college, the seed covering each figure, key order, a duplicate membership and a second Student role changing no figure, sort, search, paging, the one-college route, 405.
- `crates/server/tests/api/catalog_college_change/`: DRF's field errors (missing, blank, null, too long, unknown, not a college, not an object, a `null` body, refused token), a move as a new row carrying the graduation year with an extra membership removed, approval kept on a department change, a form body, a first college and the answer's key order, a cancelled transfer keeping its approval, campus role holders (verified roles refuse a move, a completed transfer and a first college; an unverified role does not), two changes at once, two users swapping colleges at once, and the user lock skipping suspended and missing users. `year.rs`: the graduation year on a first college, carried by a move, set with its alumni flag on the kept membership (this year and 2040 are not alumni), kept on a department-only change, every refusal with nothing written and the errors in declared order; the edit form reading the newest link even when it has the lower id, an empty year as null, and its key order.
- `crates/server/tests/api/catalog_locations/` (`reads.rs`, `writes.rs`, `races.rs`; shared fixtures in `mod.rs`):
  - access: Admins only (another user with a valid, an empty and a broken body, a bad token, no token);
  - lists: each level against SQL written per level, rows and count, with the default order, sorts and an unknown key; search (a district search ignores the country); one row and an unknown id;
  - writes at every level: JSON and form bodies, a trimmed label, the creator kept on an edit whatever the body says, an empty edit, a move, both caches dropped, refusals while in use, deletes bottom-up;
  - DRF's field errors; the seed's locations kept with their counts; every location column in the schema counted; the 405 pairs;
  - races, each waiting until MySQL shows the lock wait: a delete waiting for an insert that uses the row, a create waiting for a delete of its parent, the same country added four times at once.
  - Test rows are named `w1-loc-…`; other tests pick only seed rows, and the cleanup deletes only rows nothing refers to, so it can never cascade.
- `crates/server/tests/api/catalog_partners/` (`reads.rs`, `writes.rs`, `scope.rs`, `races.rs`; the oracle in `mod.rs`):
  - reads: each sort, search ignoring accents, the group filter (repeated, empty, with search), a page of two, one partner with its key order, an unknown id, 405;
  - writes by an Admin: refused for another user (valid, empty and broken bodies) and without a token; a create with a repeated group, then edits that keep the links' rows, move them, clear them, form bodies, an old link sent back unchanged, a delete with its links; Django's IG-list version raised once per saved write (in a Redis database of the test's own);
  - DRF's errors for every field, several at once in the serializer's order, unknown and wrong-case group ids, a list or `null` body, and an unknown id before a broken body; nothing saved;
  - per-IG leads: inside their groups, linked to at least one, refused on a partner shared with another group, a campus IG lead refused;
  - link edits at once on one partner end with one edit's groups.
  - Test rows are named `w1-cp-…` and link only IOT, MOB, PM and UIUX; the list checks leave the other tests' rows out.
- `crates/catalog/src/partners/access.rs` unit tests: the per-IG lead rule, and what a delete removes.
- `crates/catalog/src/lists.rs` unit test: a dropdown build running across a write is not kept.
- `crates/catalog/src/locations/mod.rs` unit test: each level's SQL follows the tree.
- `crates/catalog/src/college_change/` unit tests: which membership is kept, the campus role rule, the year and alumni flag a membership ends with, and the graduation year read as DRF's `RegexField`, without a database.
- `crates/server/tests/api/catalog/` (`skills.rs`, `categories.rs`, `channels.rs`, `settings.rs`; locks and fixtures in `mod.rs`): each read against SQL with key order, sorts, search and paging; access (login for reads, 403 for writes); every field error; writes with their audit rows; the skill dropdown dropped by a write; each in-use refusal (with a hidden draft task or event of the test's own); two skill creates at once; the grit flag stored exactly; app version errors, a save, the audit rows and Django's generation key deleted (in the test's Redis database); the 405 pairs. Test rows are named `w4c…`; channel and setting tests hold a lock other tests share.
- Unit and doc tests in `crates/catalog/src/skills/`, `categories.rs`, `channels.rs`, `settings/` (the version rules and the URL check, with property tests) and `trail.rs`.
