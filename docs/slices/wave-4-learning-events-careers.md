# Wave 4: learning circles, events, mentors, companies, interns and the rest

- Status: **built and verified on 2026-12-26** (mulearn-rs `main`; results under [Verification](#verification)) (discovery and blueprint done on 2026-12-25; the owner answered the scope questions the same morning, see [Decisions](#decisions)).
- Legacy: `mulearnbackend` `dev` at **a36b53e6**. Wave 3 was built against 2e750fe1; the 4 commits between them change only the landing stats, and `public/global-count/` now counts active interest groups only (ported in 9fefdaf).
- Scope: 562 operations: `dashboard/learningcircle/`, `dashboard/events/`, `hackathon/`, `dashboard/mentor/`, `dashboard/company/`, `dashboard/career-lab/`, `dashboard/intern/`, `dashboard/manage-interns/`, `dashboard/projects/`, `dashboard/problem-statements/`, `dashboard/skill/`, `dashboard/category/`, `dashboard/channels/`, `dashboard/feature/`, `dashboard/referral/`, `dashboard/media-content/` and `muComics/`. Wave 4 also ports every route waves 0 to 3 left on Django ([sub-wave 4d](#sub-waves)).

## Census

The route list comes from walking Django's URL resolver with every database and network connection refused (`tools/census.py`). The whole backend at a36b53e6 has 776 paths and 1,218 operations.

| Area | Ops | Read | Write | Public | Answer 500 (or always 400) on dev today | No caller in the workspace |
|---|---|---|---|---|---|---|
| learning circles | 61 | 18 | 43 | 3 | 12 | 26 |
| events | 51 | 26 | 25 | 4 | 0 | 14 |
| hackathon | 42 | 16 | 26 | 0 | 15 | 42 |
| mentor | 73 | 34 | 39 | 1 | 5 | 7 |
| company + career lab | 90 | 42 | 48 | 4 | 3 | 6 |
| intern + manage-interns | 93 | 46 | 47 | 0 | 19 | 30 |
| projects, problem statements, skill, category, channels, feature, referral | 78 | 25 | 53 | 2 | 16 | 29 |
| media content + muComics | 74 | 25 | 49 | 15 | 0 | 54 |
| **Total** | **562** | **232** | **330** | **29** | **70** | **208** |

"No caller" means no code in the dashboard, the app, the Discord bot, the scheduler or the authserver calls the route. The owner reported that another app, outside this workspace, uses muComics.

The legacy code (the fourteen dashboard app folders, `hackathon` and `muComics`) has 178 files and 33,413 lines, with 5.5 % comments, a largest file of 2,135 lines and nesting up to 15 levels.

## Latent bugs

Discovery logged 202 latent bugs, numbered per area: `W4-LC-n` (learning circles), `W4-EVT-n` (events), `W4-HCK-n` (hackathon), `W4-MEN-n` (mentor), `W4-COM-n` (company), `W4-CAR-n` (career lab), `W4-INT-n` (interns), `W4-PRJ-n` (projects and problem statements), `W4-CAT-n` (skill, category, channels, feature, referral), `W4-MED-n` (media content), `W4-MUC-n` (muComics) and `W4-NTF-n` (notification dispatch, found while building and verifying it: 4). Each is fixed in Rust and shows as INTENDED in parity, except the hackathon ones, which are not ported. Security-relevant ones are named here by number only; their details are in the local confidential blueprint.

The kinds that recur:
- Method and path pairs Django can never serve: Rust answers 405.
- Karma written without a limit or removed by cascades. Rust awards and takes back karma through one helper, and refuses deletes while karma logs depend on the row ([ADR 0023](../adr/0023-location-delete-refused-while-in-use.md)).
- Drafts and unpublished rows readable by anyone logged in. Each module gets one visibility rule that every list and detail uses.
- Powers granted from links nobody verified. Rust reads verified links only, as in wave 3.
- Typed notifications (`NotificationService.dispatch`) had no Rust port. Wave 4 ports them with their first producers.

## Decisions

The owner answered the four scope questions on 2026-12-25:

| Question | Answer |
|---|---|
| Hackathon and muComics have no caller in the workspace | muComics is ported ("another app uses it"); hackathon is retired ([ADR 0035](../adr/0035-hackathon-module-retired.md)) |
| Routes without a caller | Every working route is ported, with its fixes; only the pairs Django always fails on answer 405 |
| Role grants left on Django in wave 3 | Ported in wave 4, and "nothing should be left in django": every route waves 0 to 3 left on Django moves in wave 4 too |
| Delivery | Sub-waves, each verified and pushed before the next |

Every other question in the discovery files takes its recommended answer, listed for the owner's review. The CSV formula guard stays deferred to the owner, as in wave 3.

## Sub-waves

| Sub-wave | Domains | Status |
|---|---|---|
| 4a | events, learning circles, projects, problem statements, skill, category, channels, feature, referral; the hackathon retirement | Built: tests, mutants and parity done ([results](#sub-wave-4a-results)); benchmark run with 4b's |
| 4b | mentor, company, career lab; the organisation routes wave 3 left on Django (merge, transfer, import and template, karma routes, the protected routes, aliases) | Built: the organisation routes (b89bf5f), companies parts 1 and 2 and the career lab (159f261, b6179f8), mentors parts 1 and 2 (01e6301, a014768); verified ([results](#sub-waves-4b-to-4d-results)) |
| 4c | interns, media content, muComics; the role grants (single, bulk, spreadsheet import and template) | Built: media content and muComics (45c97ed), interns parts 1 and 2 and the role grants (18ebf46, a84b82c); verified ([results](#sub-waves-4b-to-4d-results)) |
| 4d | the rest of waves 0 to 2: share-profile, `rank/`, `permute/`, `qrcode-get/` ([ADR 0013](../adr/0013-keep-share-rank-permute-qrcode-routes.md)), `user-preferences/` and `userterm-approved/`, the five `register/` lookups (`lc/user-validation/`, `email-verification/`, `user-country/`, `user-state/`, `user-zone/`), `public/beat-test-count/` ([ADR 0027](../adr/0027-four-little-used-public-routes-kept.md)), push "send now" and the admin test push, the task CSV import, export and template, the IG CSV, achievements `bulk-claim/` | Built (f12efb0): 22 operations served, `PATCH user-preferences/` 405 (W2-REG-1); verified ([results](#sub-waves-4b-to-4d-results)). `cover-pic/` is ported but moves with wave 5's media module ([ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md)); `/api/schema/`, `/api/docs/` and `/api/redoc/` wait for the owner |

New shared pieces, built first in 4a: typed notifications (`notify::dispatch`), one karma award and removal helper (`tasks::karma`), and one check for stored media keys (`platform::media`).

## Verification

Each sub-wave, like waves 1 to 3: unit, property and API tests for every function; hand mutants; A/B parity against Django on local database copies (seeds 1 and 2), with one INTENDED rule per numbered bug; the per-route benchmark with its seed layer. The PGO rebuild runs once, after 4d.

### Sub-wave 4a results

Run on 2026-12-25, at commit bde206e (the last route of 4a), 95ff792 (its triage fixes and parity rules) and the parity-harness fixes after it.

- **Built:** `events` (44 dashboard operations, plus 7 event-task operations in `tasks` and the public reads), `circles` (50 ported, 11 left 405), `projects` (39 ported, 8 left 405), `catalog` (skill, category, channels, feature, referral), the hackathon retirement, and the shared pieces: typed notifications (`notify::dispatch`), `tasks::karma`, the `platform::media` key guard.
- **Tests:** 1,550 in the workspace at bde206e, all passing (468 of them API tests on `mu_test`); clippy with warnings denied, rustfmt, no source file over 400 lines. Hand mutants over 4a: 213 of 213 killed (shared pieces 58, events 39, circles 40, projects 40, catalogue 25, the global count 1, the triage fixes 10).
- **Parity:** Django and Rust on two copies of the parity database, seeds 1 and 2, reads then writes. The first run (234 regressions a seed) found the parity database's dangling references (users and companies the dev clone's rows name but no longer has; `tools/parity_seed_fix.py` repairs the copy) and three Rust defects, fixed in 95ff792: an unknown skill's 404 text, the HTTP status of an event creator's own approval (400 with body status 403, as Django), and the review audit rows (Django's typed row per tier). The confirming run: 1,472 requests, 1,055 identical, 383 different only where a numbered bug was fixed, and 34 left. All 34 were the harness: a project edit that sent images, which Django refuses and Rust takes (W4-PRJ-14), so every later write on that project differed; and the circle page, whose rule expected the Django failure W4-LC-20 fixes. With the edit split and the rule widened, the project writes ran again (166 requests: 72 identical, 94 intended, 0 regressions) and the circle page was classified again from the saved answers (2 intended).
- **Benchmarks:** the 4a GET workload (`bench/scenarios/wave4a_get.json`, 27 routes on a copy of the dev clone, because `mu_bench` has no events, circles or projects) runs with 4b's, when no build shares the machine.
- **Before cutover:** db-scripts alter 2.03 (rust-migration branch); `events.name` on the dev clone is NOT NULL without a default (a pre-1.80 column production does not have), so event inserts fail there until it is reconciled.

### Sub-waves 4b to 4d results

Run on 2026-12-26, at commit 22e9ae3 (the last fixes of the wave), cf658af (the 4c and 4d benchmark workload) and efcaf8b (the Nagle fix the benchmark called for).

- **Built:** `orgs` gains the routes wave 3 left on Django (merge, transfer, import and template, the karma routes, the protected routes, the aliases); `companies` (two parts), `career_lab`, `mentors` (two parts), `media_content`, `comics`, `interns` (two parts), the role grants in `roles` (single, bulk, spreadsheet import and template), and the 4d leftovers in `profile`, `accounts`, `groups`, `tasks`, `achievements` and `notify`. New shared pieces: `platform::wallet` (one wallet writer for task and intern karma), `platform::slug`, `platform::db::lock_chunks`.
- **Tests:** 2,435 in the workspace at 22e9ae3, all passing (707 of them API tests); clippy with warnings denied, rustfmt, no source file over 400 lines. The API tests ran clean three times in a row on the lane database after the last isolation fixes. Hand mutants over 4b to 4d: 666 of 666 killed (organisation routes 66, companies 108 and 145, mentors 34 and 58, media content 23, muComics 38, slugs 7, interns 35 and 37, the wallet writer 14, the 4d leftovers 80, parity and review fixes 21).
- **Parity:** Django and Rust on two copies of the parity database, seeds 1 and 2, reads then writes, five runs. The first runs, without rules (628 requests a seed for 4b), found harness gaps (spreadsheet answers compared as bytes, a rule reading another area's answer, setup rows a crashed run left) and Rust defects, each fixed before the next run: whole-second stamps where Django stores them, a verification answer that re-read the row as stored, a 404 text, a legacy notice, microseconds in a collaboration answer, the muComics taken-number error and link order, the achievements bulk-claim content type, and the rank card of a user without a wallet. The confirming run, over every 4b, 4c and 4d area: 2,272 requests a seed; seed 1 1,786 identical and 486 different only where a numbered bug was fixed, seed 2 1,781 and 491; **0 regressions**.
- **Found while verifying:**
  - W4-INT-31: an intern minutes write locked its team row through a binary collation, which scanned and locked every team and could deadlock with a team delete. It now locks only its own team's row.
  - W4-NTF-4: a notification for an account erased after the audience was read failed the producer's whole action (a mentor verify answered 500). The write now reads the recipients with the shared lock the foreign key takes and leaves erased accounts out. A new opt-in test log (`MULEARN_RS_TEST_LOG`) found it.
  - Four tests failed now and then under the parallel API run (lists other tests add to, two picks that could name the same account, leftovers of killed runs). They now compare the seed's rows or wait for a settled answer, and pick several accounts in one query.
- **Benchmarks:** the three wave 4 GET workloads (77 routes on copies of the parity database, [performance](../performance/README.md#wave-4-results)). Django takes 126.6 s and Rust 13.9 s on the release build; the geometric mean speed-up is ×10.4 (4a ×9.0, 4b ×14.3, 4c and 4d ×7.1), and no route is slower than Django. Idle memory is 1.3 GB for Django's workers and 55 MB for Rust. The first run had the intern CSV export slower than Django (×0.7): the server left Nagle's algorithm on, so streamed answers waited 40 ms for the client's delayed acknowledgement; fixed in efcaf8b for every route (×5.6). The PGO build, trained on the wave 0 to 4 mixes, takes 12.6 s (×11.5, with 10% less time and 26% less CPU per request than the release build) and peaks at 68 MB.
- **Slow on both:** the IG and task CSV exports (×2.6 and ×2.8): each request counts every interest group's members, or reads every task with its links, in MySQL.
