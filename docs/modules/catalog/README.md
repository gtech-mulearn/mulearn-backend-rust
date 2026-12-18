# Catalog: reference data (`crates/catalog`)

The catalog module serves the reference lists the dashboard and the public site use to fill dropdowns (countries, states, zones, districts, colleges and departments), the college list with its figures, and the route a user calls to change their college. Wave 1 adds the location writes and community partners here too.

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

Other methods answer 405 `Method "X" not allowed.`, as Django.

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

## Roles

The lists are public; a token, good or bad, is not looked at. `change-college` needs a login, and holders of a verified, active campus role (Campus Lead, Lead Enabler, Enabler, `{code} CampusIGLead` or `{code} CampusIGCoLead`) get 400 "Your campus role belongs to your current college. Ask an Admin to change it." unless they keep a membership they already have and lose no verified one at another college. They may change their department, or cancel a pending transfer; they cannot move, complete a transfer, or pick a first college.

## Data

Reads `country`, `state`, `zone`, `district`, `organization`, `department`, `college`, `user_organization_link`, `user_role_link`, `role`, `learning_circle` and `karma_activity_log`. `change-college` writes `user_organization_link`.

## Caching and freshness

The three dropdowns are cached for 60 s as ready envelope bytes, one build at a time ([ADR 0016](../../adr/0016-sixty-second-freshness.md)). Django keeps its copy for 10 minutes and clears it on its own writes, so after a location write Rust's answer can be up to 60 s old. The public lists are read on every request.

## Changes from Django

| Bug | Change |
|---|---|
| W1-B16 | Lists end their order with `id`; Django's public lists had no order, and its dropdowns ordered by a name that is not unique |
| W1-B21 | `sortBy=org` sorts the college list by name, then id (Django sorted by the organisation's id; an unknown key left it unordered). Internal names follow what the values are; the URLs do not change |
| W1-B22 | An unexpected fault in `change-college` is the 500 envelope; Django answered 400 "Error processing college request." |
| W1-B28 | A moved or new college membership waits for the campus to approve it; campus role holders cannot move (ADR 0028). A move is a new membership row, and a membership already at the requested college is kept |
| W1-B46 | An alumnus with two Student role links counts once |

## Tests

- `crates/server/tests/api/catalog_lists.rs`: each list against SQL, key order, filters, missing and repeated parameters, 405.
- `crates/server/tests/api/catalog_colleges.rs`: every college's figures against SQL written per college, the seed covering each figure, key order, a duplicate membership and a second Student role changing no figure, sort, search, paging, the one-college route, 405.
- `crates/server/tests/api/catalog_college_change.rs`: DRF's field errors (missing, blank, null, too long, unknown, not a college, not an object, a `null` body, refused token), a move as a new row carrying the graduation year with an extra membership removed, approval kept on a department change, a form body, a first college and the answer's key order, a cancelled transfer keeping its approval, campus role holders (verified roles refuse a move, a completed transfer and a first college; an unverified role does not), two changes at once, two users swapping colleges at once, and the user lock skipping suspended and missing users.
- `crates/catalog/src/college_change.rs` unit tests: which membership is kept, and the campus role rule, without a database.
