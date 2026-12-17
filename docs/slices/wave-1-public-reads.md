# Wave 1: public reads (plan)

- Status: discovery and blueprint done on 2026-12-17. The owner answered four of the eleven questions the same day (ADRs 0022–0025). The wave is paused until the owner resumes it; the remaining questions are in [Decisions needed](#decisions-needed).
- Legacy: `mulearnbackend` `dev` at 61d7c949.
- Scope: 58 routes, 85 operations: `public/`, `calendar/`, `top100/`, `app/`, `dashboard/location/`, `dashboard/college/`, `dashboard/community-partner/`, `dashboard/coupon/`. The nine public learning-circle routes are retired ([ADR 0022](../adr/0022-public-learning-circle-routes-retired.md)), so 49 routes and 76 operations are ported.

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
| public reads, calendars, app version, dropdown lists, college lists, partner reads | public | no extractor; `MaybeUser` where a token changes the answer (jobs eligibility, meeting links, the dashboard calendar) |
| location create, edit, delete | role: Admins | permission `location.write` ([ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md)), granted to Admins |
| community-partner writes | role: Admins, Associate or IG Lead | permission `community_partner.write`, granted to those roles, scoped as decided for W1-B29 |
| learning-circle reports and enrolment exports | capability: LC Reports | retired, not ported ([ADR 0022](../adr/0022-public-learning-circle-routes-retired.md)) |
| `change-college` | login (owner) | `AuthUser`, with the user row locked |

## Rust shape

Four new crates:

| Crate | Routes |
|---|---|
| `catalog` | location CRUD and dropdowns, public filter lists, college lists, `change-college`, community partners |
| `site` | global counts, IG list and detail, IG top-100, levels, the public top-100 board, profile picture, external user, campus details, jobs, career lab, app version |
| `events` | one visibility rule and the public event reads; it grows in wave 4 |
| `calendar` | session and event calendars, and the dashboard calendar |

New platform pieces, which every later wave also needs:
- `auth::MaybeUser`: optional login.
- `permission`: named permissions and the one table mapping each to the verified roles and capabilities that grant it today, with scopes ([ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md)). Handlers never compare role titles. Verified roles are read from the database and cached 60 s.
- `cache::Flight`: a TTL cache that builds each entry once.
- `throttle`: a per-client limiter keyed on the address nginx sets.
- Media helpers for IG and event images.

## Latent bugs found

34 bugs, `W1-B1` to `W1-B34`. Each is fixed in Rust and classed INTENDED in parity, unless it waits for a decision.

| # | Bug | Fix |
|---|---|---|
| W1-B1 | The learning-circle family uses model fields that no longer exist; 7 operations answer 500 | Retired, not ported ([ADR 0022](../adr/0022-public-learning-circle-routes-retired.md)) |
| W1-B2 | 12 location method/path pairs cannot work and answer 500 | Only the working pairs are routed; the rest answer 405 |
| W1-B3 | An unknown id on location PATCH or DELETE answers 500 | 400 "not found" |
| W1-B4 | Location writes fail on form bodies | JSON and form bodies both accepted |
| W1-B5 | Location PATCH accepts `created_by` from the body | Never read from the body |
| W1-B6 | Location DELETE cascades into organisations and users | Refused with 400 while any row refers to it ([ADR 0023](../adr/0023-location-delete-refused-while-in-use.md)) |
| W1-B7 | A cache outage turns a committed location write into a 500 | Best-effort invalidation after commit |
| W1-B8 | Public session calendars show every session status and bucket past sessions as "ongoing" | Decision on which statuses are shown |
| W1-B9 | Calendars are unbounded, ignore a bad month and have no tiebreak | `ORDER BY starts_at, id`; no default window; a malformed month is a 400; cached per entity and month ([ADR 0025](../adr/0025-calendars-no-default-window-strict-month.md)) |
| W1-B10 | The calendar id is trimmed for the lookup but not for the filter | Trimmed once |
| W1-B11 | The dashboard calendar answers 401, not 403/1000, for a bad token | Decision |
| W1-B12 | Public jobs list expired postings | Filtered on `expires_at` |
| W1-B13 | Public jobs run about 4 queries per row | Joins and batches |
| W1-B14 | Career lab uses the UTC date (a posting stays "ongoing" until 05:30 IST the day after its last day), has an unstable order and runs 2 queries per row | IST date ([ADR 0024](../adr/0024-day-and-month-boundaries-in-ist.md)); `id` tiebreak; joins |
| W1-B15 | IG detail loads every membership row (8,540 for one IG) and about 91 extra queries | One mentor query |
| W1-B16 | Filter lists are unordered; departments are not filtered by district | `ORDER BY name, id`; decision on a missing id |
| W1-B17 | Leaderboard ties have no tiebreak | `id` as the final key |
| W1-B18 | The top100 SQL is invalid under `ONLY_FULL_GROUP_BY` | Decision: retire or rewrite |
| W1-B19 | `gta-sandshore` calls out and writes a file on every request | Decision: retire, or a cache with no file |
| W1-B20 | Coupon success is a constant outside the envelope | Decision: retire or keep the shape |
| W1-B21 | College list parameters are mislabelled; "sort by org" sorts by id | Honest parameter names; decision on the sort |
| W1-B22 | A bare `except` hides real faults on `change-college` | Unexpected errors become the 500 envelope |
| W1-B23 | Community-partner IG links are not written atomically | One transaction; duplicates removed; IG list cache bumped after commit |
| W1-B24 | The external API limiter can answer 500 | Atomic counter; a missing settings row means private |
| W1-B25 | Waiting requests poll in worker threads while a board cache rebuilds (677 ms) | One shared build |
| W1-B26 | The public event sort map has a dead key and forces a direction | Behaviour kept; dead key dropped |
| W1-B27 | One file-system check per row for profile pictures | One directory listing per snapshot |
| W1-B28 to W1-B34 | Security findings | Fixed; details in the confidential wave-1 blueprint |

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
4. Calendars, after the W1-B8 and W1-B33 decisions (W1-B9: [ADR 0025](../adr/0025-calendars-no-default-window-strict-month.md); month bounds in IST: [ADR 0024](../adr/0024-day-and-month-boundaries-in-ist.md)). The dashboard calendar goes last in this group because both clients call it.
5. College lists.
6. Admin location and community-partner routes. Location DELETE refuses a row that is in use ([ADR 0023](../adr/0023-location-delete-refused-while-in-use.md)).
7. `change-college`, after the W1-B28 decision, because both clients call it.

## Test, parity and benchmark plan

- **Unit and property tests:**
  - IST today, day and month bounds (ADR 0024);
  - calendar buckets (exactly one bucket for any clock);
  - the sort-map rules;
  - month parsing;
  - the event visibility predicate.
- **Integration tests on `mu_test`:**
  - anonymous, learner, IG lead, Associate and Admin tokens for every route;
  - concurrency tests for `change-college`, partner link sync, and a location DELETE racing an insert that uses the row;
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

## Decisions needed

Answered on 2026-12-17:

- **Learning-circle family (W1-B1):** retired ([ADR 0022](../adr/0022-public-learning-circle-routes-retired.md)). The dashboard's `dashboard/learningcircle/…` routes are not affected.
- **Calendars without `month` (W1-B9):** no default window and no cap; a malformed month is a 400 ([ADR 0025](../adr/0025-calendars-no-default-window-strict-month.md)).
- **Location DELETE (W1-B6):** refused while in use ([ADR 0023](../adr/0023-location-delete-refused-while-in-use.md)).
- **Career lab day boundary (W1-B14):** IST ([ADR 0024](../adr/0024-day-and-month-boundaries-in-ist.md)). Calendar months follow IST too.

Still open:

- Q2. **Retire** `beat-test-count`, `gta-sandshore`, `top100/leaderboard` and `verify-coupon`?
- Q3. **`change-college` (W1-B28):** a security decision. The question is in the confidential wave-1 blueprint.
- Q4. **Public session calendars (W1-B8):** which statuses are shown, and what counts as "ongoing"?
- Q5. **Event visibility (W1-B33):** a security decision. The question is in the confidential wave-1 blueprint.
- Q7. **Dashboard calendar with a bad token (W1-B11):** 401, or 403 with `statusCode: 1000` like every other route?
- Q9. **Community-partner writes (W1-B29):** a security decision. The question is in the confidential wave-1 blueprint.
- Q11. **Public pages (W1-B34):** a security decision. The question is in the confidential wave-1 blueprint.
- Q12. **Monthly leaderboards (wave 0):** they still use the UTC month, as Django does. Move them to the IST month too ([ADR 0024](../adr/0024-day-and-month-boundaries-in-ist.md))? It changes which karma counts in which month.
