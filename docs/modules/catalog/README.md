# Catalog: reference data (`crates/catalog`)

The catalog module serves the reference lists the dashboard and the public site use to fill dropdowns (countries, states, zones, districts, colleges and departments), the college list with its figures, and the route a user calls to change their college. It also serves the location admin pages; wave 1 adds community partners here too.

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

`{level}` is `countries`, `states`, `zones` or `districts`. Other methods answer 405 `Method "X" not allowed.`, as Django. That includes the 12 pairs Django routed but could not serve: PATCH and DELETE without an id, POST with one (W1-B2).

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

- The body takes `org_id` (a college, required) and `department_id` (optional, may be null), as JSON or a form, with DRF's field errors in `message`.
- The caller ends with one college membership:
  - if they already have one at the requested college, it stays, with its verified state (a verified one first, else the newest). So a department change needs no approval, and choosing the old college again cancels a pending transfer without losing the approval;
  - otherwise a new, unverified membership is added. On a move it keeps the department, graduation year and alumni flag of the newest membership, as Django's moved row did. It is a new row, so an approval of the old membership in the queue cannot land on the new college.
  - Every other college membership is removed.
- A new membership is unverified until the new campus's Campus Lead or an Admin approves it in the existing queue, and the message says so ([ADR 0028](../../adr/0028-college-change-waits-for-campus-approval.md)).
- The department changes only when `department_id` is given.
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

## Roles

The location admin routes need `location.read` (GET) or `location.write` (POST, PATCH, DELETE), both granted to Admins; anyone else gets 403 "You do not have the required role to access this page." before the body is parsed. The other lists are public; a token, good or bad, is not looked at. `change-college` needs a login, and holders of a verified, active campus role (Campus Lead, Lead Enabler, Enabler, `{code} CampusIGLead` or `{code} CampusIGCoLead`) get 400 "Your campus role belongs to your current college. Ask an Admin to change it." unless they keep a membership they already have and lose no verified one at another college. They may change their department, or cancel a pending transfer; they cannot move, complete a transfer, or pick a first college.

## Data

Reads `country`, `state`, `zone`, `district`, `organization`, `department`, `college`, `user_organization_link`, `user_role_link`, `role`, `learning_circle` and `karma_activity_log`; a location delete also counts `user`, `hackathon`, `user_partner` and `company`. `change-college` writes `user_organization_link`; the location admin routes write `country`, `state`, `zone` and `district`.

## Caching and freshness

The three dropdowns are cached for 60 s as ready envelope bytes, one build at a time ([ADR 0016](../../adr/0016-sixty-second-freshness.md)). A location write through Rust drops them at once on the instance that served it, and in Django's cache; other Rust instances refresh within 60 s. Django keeps its copy for 10 minutes and clears it on its own writes, so while Django still serves some location writes, Rust's answer can be up to 60 s old after one of them. The public lists and the admin lists are read on every request.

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

## Tests

- `crates/server/tests/api/catalog_lists.rs`: each list against SQL, key order, filters, missing and repeated parameters, 405.
- `crates/server/tests/api/catalog_colleges.rs`: every college's figures against SQL written per college, the seed covering each figure, key order, a duplicate membership and a second Student role changing no figure, sort, search, paging, the one-college route, 405.
- `crates/server/tests/api/catalog_college_change.rs`: DRF's field errors (missing, blank, null, too long, unknown, not a college, not an object, a `null` body, refused token), a move as a new row carrying the graduation year with an extra membership removed, approval kept on a department change, a form body, a first college and the answer's key order, a cancelled transfer keeping its approval, campus role holders (verified roles refuse a move, a completed transfer and a first college; an unverified role does not), two changes at once, two users swapping colleges at once, and the user lock skipping suspended and missing users.
- `crates/server/tests/api/catalog_locations/` (`reads.rs`, `writes.rs`, `races.rs`; shared fixtures in `mod.rs`):
  - access: Admins only (another user with a valid, an empty and a broken body, a bad token, no token);
  - lists: each level against SQL written per level, rows and count, with the default order, sorts and an unknown key; search (a district search ignores the country); one row and an unknown id;
  - writes at every level: JSON and form bodies, a trimmed label, the creator kept on an edit whatever the body says, an empty edit, a move, both caches dropped, refusals while in use, deletes bottom-up;
  - DRF's field errors; the seed's locations kept with their counts; every location column in the schema counted; the 405 pairs;
  - races, each waiting until MySQL shows the lock wait: a delete waiting for an insert that uses the row, a create waiting for a delete of its parent, the same country added four times at once.
  - Test rows are named `w1-loc-…`; other tests pick only seed rows, and the cleanup deletes only rows nothing refers to, so it can never cascade.
- `crates/catalog/src/lists.rs` unit test: a dropdown build running across a write is not kept.
- `crates/catalog/src/locations/mod.rs` unit test: each level's SQL follows the tree.
- `crates/catalog/src/college_change.rs` unit tests: which membership is kept, and the campus role rule, without a database.
