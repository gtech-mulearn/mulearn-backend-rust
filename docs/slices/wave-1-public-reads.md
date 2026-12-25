# Wave 1: public reads (plan)

- Status: discovery and blueprint done on 2026-12-17. The owner answered all eleven questions the same day (ADRs 0022, 0023 and 0025–0033; see [Decisions](#decisions)). Built 2026-12-18 to 2026-12-19; verified on 2026-12-19 (tests, parity, benchmarks: see [Verification](#verification)). Ready for cutover route group by route group.
- Legacy: `mulearnbackend` `dev` at 61d7c949.
- Scope: 58 routes, 85 operations: `public/`, `calendar/`, `top100/`, `app/`, `dashboard/location/`, `dashboard/college/`, `dashboard/community-partner/`, `dashboard/coupon/`. The nine public learning-circle routes are retired ([ADR 0022](../adr/0022-public-learning-circle-routes-retired.md)) and `public/beat-test-count/` stayed on Django ([ADR 0027](../adr/0027-four-little-used-public-routes-kept.md); ported in wave 4d), so 48 routes and 75 operations are ported.

## Census

| Domain | Routes | Ops | Read | Write | Answer 500 on dev today | No caller in the workspace |
|---|---|---|---|---|---|---|
| public | 31 | 31 | 31 | 0 | 7 (the learning-circle family) | 24 |
| calendar | 8 | 8 | 8 | 0 | 0 | 7 |
| top100 | 1 | 1 | 1 | 0 | depends on the MySQL `sql_mode` | 1 |
| app | 1 | 1 | 1 | 0 | 0 | 0 |
| location | 11 | 35 | 11 | 24 | 12 | 16 |
| college | 3 | 3 | 2 | 1 | 0 | 1 |
| community-partner | 2 | 5 | 2 | 3 | 0 | 0 |
| coupon | 1 | 1 | 1 | 0 | 0 | 1 |
| **Total** | **58** | **85** | **57** | **28** | **19 (+1)** | **50** |

"No caller" means no code in the dashboard, the app, the Discord bot, the scheduler, the authserver or the media worker calls the route. The marketing site and partner sites are outside the workspace, so the production access logs must be checked before anything is retired.

**Callers that exist:**
- **Dashboard:** `public/jobs/`, `public/ig/{pk}/`, `public/events/` (list, featured, detail), `dashboard/calendar/events/`, the location admin pages and dropdowns, `dashboard/college/`, `change-college`, the community-partner admin pages.
- **App:** `public/global-count/`, `public/ig/list/`, `public/events/featured/`, `public/ig/{pk}/`, `dashboard/calendar/events/`, `app/version/`, `change-college`.

The legacy code these routes live in (12 Django app folders, wider than the wave-1 views alone) has 83 files and 16,856 lines, with 5.5 % comments, a largest file of 1,763 lines and nesting up to 15 levels.

## Access

| Group | Access | Rust mechanism |
|---|---|---|
| public reads, calendars, app version, dropdown lists, college lists, partner reads | public | no extractor; `MaybeUser` where a token changes the answer (jobs eligibility, meeting links, event visibility, the calendars) |
| location create, edit, delete | role: Admins | permission `location.write` ([ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md)), granted to Admins |
| community-partner writes | role: Admins, Associate or IG Lead | permission `community_partner.write`: Admins, Associate and "IG Lead" for any partner; "{code} IGLead" for partners linked only to IGs they lead, and to at least one ([ADR 0032](../adr/0032-ig-leads-edit-their-own-igs-partners.md)) |
| learning-circle reports and enrolment exports | capability: LC Reports | retired, not ported ([ADR 0022](../adr/0022-public-learning-circle-routes-retired.md)) |
| `change-college` | login (owner) | `AuthUser`, with the user row locked; campus role holders refused; a new college is pending approval ([ADR 0028](../adr/0028-college-change-waits-for-campus-approval.md)) |

## Rust shape

Four new crates:

| Crate | Routes |
|---|---|
| `catalog` | location CRUD and dropdowns, public filter lists, college lists, `change-college`, community partners |
| `site` | global counts, IG list and detail, IG top-100, levels, the public top-100 board, the TOP100 board, GTA Sandshore, profile picture, external user, campus details, jobs, career lab, app version, coupon check |
| `events` | one visibility rule ([ADR 0030](../adr/0030-one-event-visibility-rule.md)) and the public event reads; it grows in wave 4 |
| `calendar` | session and event calendars, and the dashboard calendar |

New platform pieces, which every later wave also needs:
- `auth::MaybeUser`: optional login.
- `permission`: named permissions and the one table mapping each to the verified roles and capabilities that grant it today, with scopes ([ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md)). Handlers never compare role titles. Verified roles are read from the database and cached 60 s.
- TTL caches that build each entry once when many requests arrive together (moka's `try_get_with`), weighed by size where a key can hold a large answer.
- `throttle`: a per-client limiter keyed on the address nginx sets.
- Media helpers for IG and event images.

## Latent bugs found

48 bugs, `W1-B1` to `W1-B48`. Each is fixed in Rust and classed INTENDED in parity, unless it waits for a decision.

| # | Bug | Fix |
|---|---|---|
| W1-B1 | The learning-circle family uses model fields that no longer exist; 7 operations answer 500 | Retired, not ported ([ADR 0022](../adr/0022-public-learning-circle-routes-retired.md)) |
| W1-B2 | 12 location method/path pairs cannot work and answer 500 | Only the working pairs are routed; the rest answer 405 |
| W1-B3 | An unknown id on location PATCH or DELETE answers 500 | 400 "not found" |
| W1-B4 | Location writes fail on form bodies, and a JSON body that is not an object answers 500 | JSON and form bodies both accepted; a body that is not an object gets DRF's 400 |
| W1-B5 | Location PATCH accepts `created_by` from the body | Never read from the body |
| W1-B6 | Location DELETE cascades into organisations and users | Refused with 400 while any row refers to it ([ADR 0023](../adr/0023-location-delete-refused-while-in-use.md)) |
| W1-B7 | A cache outage turns a committed location write into a 500 | Best-effort invalidation after commit |
| W1-B8 | Public session calendars show every session status and bucket past sessions as "ongoing" | The dashboard calendar's status and bucket rule ([ADR 0029](../adr/0029-public-session-calendars-follow-the-dashboard.md)) |
| W1-B9 | Calendars are unbounded, ignore a bad month and have no tiebreak | `ORDER BY starts_at, id`; no default window; a malformed month is a 400; cached per entity and month ([ADR 0025](../adr/0025-calendars-no-default-window-strict-month.md)) |
| W1-B10 | The calendar id is trimmed for the lookup but not for the filter | Trimmed once |
| W1-B11 | The dashboard calendar answers 401, not 403/1000, for a bad token | 403/1000 like every route ([ADR 0031](../adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md)) |
| W1-B12 | Public jobs list expired postings | Filtered on `expires_at` |
| W1-B13 | Public jobs run about 4 queries per row | Joins and batches |
| W1-B14 | Career lab has an unstable order and runs 2 queries per row | `id` tiebreak; joins. The UTC date is kept, as Django ([ADR 0026](../adr/0026-days-and-months-stay-utc.md)) |
| W1-B15 | IG detail loads every membership row (8,540 for one IG) and about 91 extra queries | One mentor query |
| W1-B16 | Filter lists are unordered; departments are not filtered by district | `ORDER BY name, id`. A missing id keeps Django's answer: the routes have no caller (team decision) |
| W1-B17 | Leaderboard ties have no tiebreak | `id` as the final key |
| W1-B18 | The top100 SQL is invalid under `ONLY_FULL_GROUP_BY` | Kept and rewritten ([ADR 0027](../adr/0027-four-little-used-public-routes-kept.md)) |
| W1-B19 | `gta-sandshore` calls out and writes a file on every request | Kept; a 5-minute shared cache, last good value, no file ([ADR 0027](../adr/0027-four-little-used-public-routes-kept.md)) |
| W1-B20 | Coupon success is a constant outside the envelope | Kept with its shape ([ADR 0027](../adr/0027-four-little-used-public-routes-kept.md)) |
| W1-B21 | College list parameters are mislabelled; "sort by org" sorts by id | `sortBy=org` sorts by college name, then id; the dashboard's college-levels page passes it through (team decision). Internal names follow what the values are; URLs do not change |
| W1-B22 | A bare `except` hides real faults on `change-college` | Unexpected errors become the 500 envelope |
| W1-B23 | Community-partner IG links are not written atomically | One transaction; duplicates removed; links that stay keep their row; Django's IG-list version bumped after the commit |
| W1-B24 | The external API limiter can answer 500 | Atomic counter; a missing settings row means private |
| W1-B25 | Waiting requests poll in worker threads while a board cache rebuilds (677 ms) | One shared build |
| W1-B26 | The public event sort map has a dead key and forces a direction | Behaviour kept; dead key dropped |
| W1-B27 | One file-system check per row for profile pictures | One directory listing per snapshot |
| W1-B35 | Found while building wave 1, in the wave 0 port: `PATCH ig-edit/` writes member-label role links in SQL, which Django's `UserRoleLink` signals never see, so Django kept the old role set cached for up to 60 s | The edit bumps Django's per-user role version (`Permissions::invalidate`). Not visible on the wire |
| W1-B36 | Found while porting `public/list/levels/`: deleted tasks still marked open are listed, and tasks within a level have no order | Deleted tasks are left out, as in wave 0's profile levels; tasks ordered by `id` |
| W1-B37 | `public/list-ig/` and the two `global-count` lists have no order | `list-ig` by name, then `id`; the count lists by their key |
| W1-B38 | Found while porting the public event detail: deleted tasks linked to the event are listed, and linked tasks and collaborators have no order | Deleted tasks left out; tasks by id, collaborators by when they were added, then id |
| W1-B39 | Found while porting the public event lists: a well-formed but impossible date (`2026-02-30`) in `start_date` or `end_date` answers 500 | Ignored like any other bad date |
| W1-B40 | Found while porting the IG list and detail: impact projects, their team and links, mentors, community partners, and media sessions on the same day have no order | Projects and links by when they were added; team by user id (the dashboard list's order); mentors and partners by when they were linked; sessions by date, then link id |
| W1-B41 | Found while porting the public jobs list: a karma or level rule whose value is not an integer answers 500 for every logged-in viewer of the whole list; postings (without `sortBy`) and their rules have no order | Such a rule is not met, with its usual message; postings newest first, then id; rules by when they were added, then id |
| W1-B42 | Found while porting the boards: the public top-100, the IG top-100 and the external user card list interest groups the user has left; the campus page counts them as members and counts a member's karma once per link | Only the groups the user is in now, each member once |
| W1-B44 | Found while porting the campus page: social links, execom, chapters, and the group and circle lists have no order or tiebreak; learning circles with the same title and group are merged into one row | Ordered (oldest first, link id, or most members then name); one row per circle |
| W1-B45 | Found while porting the campus page: revoked Campus Lead and execom role links are still shown | Only active role links |
| W1-B43 | Found while porting the IG top-100: the public route runs its 1,150 ms query on every request, uncached | Cached 60 s per set of group names |
| W1-B46 | Found while porting the college list: an alumnus with two Student role links is counted twice | Each alumni membership counts once |
| W1-B47 | Found while porting the location writes: the serializers declare `label` themselves, so DRF drops the model's rules. A name over 75 characters reaches MySQL and answers 500, and a second country of the same name is saved though the model marks the name unique (the database has no unique index) | DRF's 75-character message; a country name already used (ignoring case and accents, as MySQL compares) is refused with DRF's unique message |
| W1-B48 | Found while porting the community partners: the list is ordered by name alone, so partners of the same name can swap places between pages | Name, then id |
| W1-B28 to W1-B34 | Security findings | Fixed; decisions in ADRs [0028](../adr/0028-college-change-waits-for-campus-approval.md), [0030](../adr/0030-one-event-visibility-rule.md), [0032](../adr/0032-ig-leads-edit-their-own-igs-partners.md) and [0033](../adr/0033-private-profiles-on-public-reads.md); details in the confidential wave-1 blueprint |

## Heavy queries today (SQL time on the 50k-user bench database)

| Route | Time | Note |
|---|---|---|
| `public/list-ig-top100/` (2 IGs) | 1,150 ms | Public, uncached |
| `public/leaderboard/top-100/` rebuild | 677 ms | Cached 300 s |
| `public/ig/{pk}/` | 10 ms plus about 91 queries | 8,540 rows loaded |
| `calendar/company/{id}/sessions/` without `month` | 15 ms, 510 rows | Unbounded |

## Cutover order

1. Cheap cached reads: app version, location dropdowns, public filter lists, levels, IG list, global count, profile picture.
2. Public content reads with callers: public events, IG list and detail, jobs.
3. The remaining public reads.
4. Calendars (W1-B8: [ADR 0029](../adr/0029-public-session-calendars-follow-the-dashboard.md); W1-B33: [ADR 0030](../adr/0030-one-event-visibility-rule.md); W1-B11: [ADR 0031](../adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md); W1-B9: [ADR 0025](../adr/0025-calendars-no-default-window-strict-month.md); month bounds stay UTC: [ADR 0026](../adr/0026-days-and-months-stay-utc.md)). The dashboard calendar goes last in this group because both clients call it.
5. College lists.
6. Admin location and community-partner routes. Location DELETE refuses a row that is in use ([ADR 0023](../adr/0023-location-delete-refused-while-in-use.md)).
7. `change-college` ([ADR 0028](../adr/0028-college-change-waits-for-campus-approval.md)), last because both clients call it.

## Test, parity and benchmark plan

- **Unit and property tests:**
  - calendar buckets (exactly one bucket for any clock);
  - the sort-map rules;
  - month parsing;
  - the event visibility predicate.
- **Integration tests on `mu_test`:**
  - anonymous, learner, IG lead, Associate and Admin tokens for every route;
  - concurrency tests for `change-college`, partner link sync, and a location DELETE racing an insert that uses the row;
  - the visibility table of ADR 0030 for every scope and viewer, and the per-IG lead partner rule of ADR 0032;
  - the foreign keys to the location tables, read from `information_schema`, match the list in code (ADR 0023).
- **Parity:**
  - mu_dev plus three seeded copies of the bench database;
  - INTENDED rules per W1 bug;
  - set comparison for lists that are unordered on dev;
  - a frozen clock window for buckets;
  - throttles off on the Django side.
- **Writes run on throwaway copies only.** Location DELETE needs a fresh copy every run.
- **Seeding:** the bench database has almost no events, and no learning circles, jobs, hiring rows, college rows, partners, app settings or coupons. `scripts/seed_bench.py` is extended before the event, job, career-lab, college and partner benchmarks mean anything.
- **Baseline:** Django was measured on 2026-12-17 on the 20 GET routes that work with today's data: 58.8 s for 21,960 requests, peak 2,458 MB ([performance](../performance/README.md#wave-1-baseline-django-only)). Public IG detail and IG top 100 are the slowest, at about 1.7 s and 1 s per request.

## Verification

Run on 2026-12-19, at commit 637eae1 and later.

- **Tests:** 321 in the workspace (unit, property, doc and integration on `mu_test`), all passing; clippy with warnings denied, rustfmt.
- **Parity:** 5 seeds, waves 0 and 1 together: 2,580 requests, 1,990 MATCH, 590 INTENDED, 0 REGRESSION (after the last fix) ([parity](../operations/parity.md)). Parity found two bugs in the port and five gaps in the harness, all fixed before the clean run.
- **Benchmarks:** [performance](../performance/README.md#wave-1-results). The 20 unseeded GETs take Django about 60 s and Rust about 3.3 s; the 20 GETs on the wave 1 data layer take Django 101 s and Rust 21 s. Geometric mean over the 40 mixes ×24.8; no route is slower than Django. Peak memory is about 2.4 GB for Django's workers and under 110 MB for Rust.
- **Found while verifying:**
  - MySQL 8's `caching_sha2_password` needs TLS for a full login, which every login is after a MySQL restart; the pool now uses TLS when the server offers it, like mysqlclient ([database and state](../modules/platform/database-and-state.md)).
  - The logged-in events list was slower than Django's: the visibility rule ran correlated subqueries per event. It now reads the viewer's organisations and IGs once, as Django does ([events](../modules/events/README.md)).
- **Follow-ups (not blocking cutover):** the anonymous events list and the college list are about 2× Django but spend their time in MySQL. Each COUNT and page query does an index merge over about 7,000 index entries. For the events lists the owner chose an index: `db-scripts` alter 1.97 (two composite indexes in place of two one-column ones; public list 258 → 992 requests a second on Rust, logged-in list 140 → 470). For the college list, alter 1.98 widens two indexes so its member, alumni and karma figures come from the indexes alone (college list 90 → 323 requests a second on Rust, Django 16.5 → 120.6). Neither alter is deployed.

## Decisions

All answered by the owner on 2026-12-17:

| # | Question | Answer |
|---|---|---|
| 1 | Learning-circle family (W1-B1) | Retired ([ADR 0022](../adr/0022-public-learning-circle-routes-retired.md)); `dashboard/learningcircle/…` is not affected |
| 2 | Retire `beat-test-count`, `gta-sandshore`, `top100/leaderboard`, `verify-coupon` | Kept for now ([ADR 0027](../adr/0027-four-little-used-public-routes-kept.md)); `beat-test-count` stayed on Django until wave 4d |
| 3 | `change-college` (W1-B28) | A new college waits for campus approval; campus role holders are refused ([ADR 0028](../adr/0028-college-change-waits-for-campus-approval.md)) |
| 4 | Public session calendars (W1-B8) | Follow the dashboard calendar ([ADR 0029](../adr/0029-public-session-calendars-follow-the-dashboard.md)) |
| 5 | Event visibility (W1-B33) | Anonymous: global only; logged in: global plus their own scopes ([ADR 0030](../adr/0030-one-event-visibility-rule.md)) |
| 6 | Calendars without `month` (W1-B9) | No default window or cap; a malformed month is a 400 ([ADR 0025](../adr/0025-calendars-no-default-window-strict-month.md)) |
| 7 | Dashboard calendar with a bad token (W1-B11) | 403/1000 like every route ([ADR 0031](../adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md)) |
| 8 | Location DELETE (W1-B6) | Refused while in use ([ADR 0023](../adr/0023-location-delete-refused-while-in-use.md)) |
| 9 | Community-partner writes (W1-B29) | Per-IG leads may write their own IG's partners ([ADR 0032](../adr/0032-ig-leads-edit-their-own-igs-partners.md)) |
| 10 | Career lab day boundary (W1-B14) | UTC, as Django ([ADR 0026](../adr/0026-days-and-months-stay-utc.md)); ADR 0024 recorded IST by mistake and is superseded |
| 11 | Private users on public pages (W1-B34) | Boards keep names; the external lookup treats private as missing ([ADR 0033](../adr/0033-private-profiles-on-public-reads.md)) |
