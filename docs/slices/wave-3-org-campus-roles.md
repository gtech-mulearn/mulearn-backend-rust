# Wave 3: organisations, campus and roles

- Status: **built and verified on 2026-12-25** (mulearn-rs `main`). Discovery and the blueprint were done the same night. The owner asked for the wave to go ahead overnight, so every question was answered with its recommended default; the owner reviews them (see [Decisions](#decisions)). Every route of the scope is served by Rust; those this wave left on Django (see "Stayed on Django") were ported in wave 4. Results are under [Verification](#verification).
- Legacy: `mulearnbackend` `dev` at **2e750fe1**. Wave 2 was built against beb30fd0; the 6 commits between them are covered under [Drift](#drift-since-wave-2).
- Scope: 179 operations: `dashboard/organisation/`, `protected/organisation/`, `dashboard/campus/`, `public/campus-details/` (done in wave 1), `dashboard/zonal/`, `dashboard/district/`, `dashboard/affiliation/`, `dashboard/roles/`, `dashboard/enabler/`, `dashboard/home/` and the new `public/enablers/`.

## Census

The route list comes from walking Django's URL resolver with every database and network connection refused (`tools/census.py`). The whole backend at 2e750fe1 has 776 paths and 1,218 operations.

| Area | Ops | Read | Write | Public | Answer 500 (or always 400) on dev today | No caller in the workspace |
|---|---|---|---|---|---|---|
| organisation + protected organisation | 58 | 19 | 39 | 4 | 22 | 41 |
| campus + public campus details | 58 | 35 | 23 | 1 | 9 | 26 |
| zonal + district | 14 | 14 | 0 | 0 | 0 | 0 |
| affiliation + roles | 38 | 13 | 25 | 0 | 16 | 18 |
| enabler, home, public enablers | 11 | 8 | 3 | 1 | 1 | 4 |
| **Total** | **179** | **89** | **90** | **6** | **48** | **89** |

"No caller" means no code in the dashboard, the app, the Discord bot, the scheduler or the authserver calls the route. Nothing is retired before a production access-log check.

The legacy code (the eight Django app folders, the campus-details view and the protected organisation views) has 36 files and 7,735 lines, with 4.9 % comments, a largest file of 1,213 lines and nesting up to 10 levels.

## Latent bugs

Discovery logged 103 latent bugs, numbered per area: `W3-ORG-n` (organisation), `W3-CMP-n` (campus), `W3-ZD-n` (zonal and district), `W3-ROL-n` (roles and affiliation), `W3-ENH-n` (enabler and home). Each is fixed in Rust and shows as INTENDED in parity. Security-relevant ones are named here by number only.

The kinds that recur:
- Method and path pairs Django can never serve: Rust answers 405.
- Scopes and member counts read from links nobody verified. Rust reads verified links only, and one definition of "member" serves every card, list, rank and chart.
- Wrong numbers: a monthly window that is empty in December, a rank grouped by the wrong key, karma counted twice for users with two links, a streak that never lapses.
- Deletes that cascade into data other users own (affiliations, departments, organisations). Rust refuses while the row is in use, as [ADR 0023](../adr/0023-location-delete-refused-while-in-use.md) does for locations.
- No audit row for role, campus-role or organisation changes. Rust writes one (alter 2.02).

## Architecture

| Crate | Owns |
|---|---|
| `campus` (new) | the verified-college and region scope, the membership query, zonal and district dashboards (one implementation for both), campus staff pages and writes, the enabler workspace |
| `roles` (new) | role CRUD, role list and CSV, users per role, bulk role removal |
| `orgs` (new) | organisation lists, CRUD, CSV, details, departments, affiliations, organisation-request verification |
| `profile` (exists) | adds the learner home summary and streak |
| `site` (exists) | adds the public enablers list |

### Stayed on Django

Both groups are served since wave 4:

- Role grants (single, bulk and the spreadsheet import) and their template: they also run intern onboarding, mentor scopes and company staff grants, so they moved with those modules (wave 4c).
- Organisation merge, transfer, import and its template, the organisation karma routes (405, W3-ORG-2), the two protected organisation routes, and organisation route aliases nobody calls (wave 4b).

## Drift since wave 2

Six commits in `api/common`: the new paginated `public/enablers/` list (ported in this wave) and a hiring count on the landing-stats websocket, which stays on Django. `public/global-count/` did not change.

## Verification

Run on 2026-12-25, at commit ace49c1 (the last route of the wave), 28098a0 (its last parity rules) and 6410358 (the figures cache the benchmark called for).

- **Tests:** 1,195 in the workspace (818 unit, property and integration tests, 397 of them API tests on `mu_test`, and 377 doc tests), all passing; clippy with warnings denied, rustfmt, no source file over 400 lines. Hand mutants over the wave: 389 of 389 killed (organisations 53, campus pages 55, campus activity 58, campus role writes 39, zonal and district 46, enabler 43, home 36, roles 33, affiliations 14, the campus staff gate 7, the region figures cache 5).
- **Two lanes, one gate:** the wave was built in two lanes at once. Both wrote a campus staff check; the merge kept one (`campus::staff`), which the college pages, the role writes and the chapter routes now share, with Django's two spellings of "no organization" kept per route.
- **Parity:** Django and Rust ran side by side on two copies of the parity database (wave 3, seeds 1 and 2, reads then writes): 652 requests, 333 identical and 300 different only where a numbered bug was fixed, each difference checked by its own rule against the Rust copy. The 19 left were the campus activity reads, added last, whose rules were not written yet; with them the same reads ran again (48 requests): 0 regressions. The PGO binary of 6410358 then ran the seed 1 reads (104 requests) and the zonal and district cases of both seeds (112 requests, the figures cache live across them): 0 regressions. Parity found no defect in the Rust code this wave; the differences it raised needed rules, and one Django write the port refuses needed the harness to undo it after each seed.
- **Benchmarks:** the wave 3 GET workload on mu_bench (25 routes, 16 connections, [performance](../performance/README.md#wave-3-results)). Django takes 218.4 s and Rust 38.8 s on the release build; the geometric mean speed-up over the 25 routes is ×5.6, and no route is slower than Django. Idle memory is 1.3 GB for Django's workers and 117 MB for Rust. The PGO build ([`scripts/pgo_build.sh`](../../scripts/pgo_build.sh), now trained on the wave 0 to 3 mixes) is 5.4 % faster than the release build on the same routes (8.3 % on the cheap ones), at 108 MB idle and 158 MB peak. The first release run had the zonal details slower than Django (×0.62): each request summed the zone's 6,355 members, wallets and month of logs (146 ms of MySQL). The figures are now kept a minute per region, as the region ranking was (6410358): ×84 for the zone, ×30 for the district.
- **Found while verifying:**
  - The zonal and district details were slower than, or level with, Django on the first benchmark run (see Benchmarks); fixed in 6410358.
  - A rate-limit test (`accounts::lists::the_place_search_is_limited_per_client`) fails when the machine is loaded, because its requests then span two rate windows. It passes alone; it predates this wave.
  - The API tests skip without a word when `MULEARN_RS_TEST_ENV_FILE` is unset; every suite of this wave set it.
- **Slow on both:** the zonal student list (about 1 s a request: each member ranked against the zone's others), the role list (each role's links counted, 42,634 for Student) and the public enabler list. A kept count or an index would take them further; that is a schema change, left to the owner.
- **Before cutover:** db-scripts alters 2.00 to 2.02 (rust-migration branch) must run; the dashboard's zonal and district pages must stop requiring `user_id` and `lead_number` (C-Q5) and drop Admin from their role lists (C-Q6); three read-only counts run on a fresh clone first (unverified College links held by leads, holders per system role, organisations per affiliation).

## Decisions

The owner asked for the wave to proceed overnight on 2026-12-24. Each open question was answered with its recommended default and is listed for review; a reversed default becomes a follow-up commit.

- Scopes: a lead's college or region, and an enabler's campuses, come from verified College links only.
- Members: a verified College link of an active account, counted once.
- Region rank: total member karma per region, ties by name.
- Campus roles: only the Campus Lead hands over the Campus Lead or Lead Enabler role; executive-committee changes touch only executive-committee roles, from an allow-list; every change is audited and sent to Discord.
- Roles: system role titles cannot be renamed, deleted or reused; a role can be deleted only when nobody holds it; there are always at least two verified Admins.
- Deletes of affiliations, departments and organisations are refused while in use.
- The enabler workspace gets one named permission (an amendment to [ADR 0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md)).
- CSV cell escaping is left to the owner: it would change the bytes of every export, waves 1 and 2 included, so wave 3 exports quote cells exactly as Django does.
