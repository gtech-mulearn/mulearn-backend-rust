# Wave 4: learning circles, events, mentors, companies, interns and the rest

- Status: **4a built and checked against Django; 4b, 4c and 4d built, their parity in progress** (discovery and blueprint done on 2026-12-25; the owner answered the scope questions the same morning, see [Decisions](#decisions)).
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

Discovery logged 202 latent bugs, numbered per area: `W4-LC-n` (learning circles), `W4-EVT-n` (events), `W4-HCK-n` (hackathon), `W4-MEN-n` (mentor), `W4-COM-n` (company), `W4-CAR-n` (career lab), `W4-INT-n` (interns), `W4-PRJ-n` (projects and problem statements), `W4-CAT-n` (skill, category, channels, feature, referral), `W4-MED-n` (media content), `W4-MUC-n` (muComics) and `W4-NTF-n` (notification dispatch, found while building it: 3 so far). Each is fixed in Rust and shows as INTENDED in parity, except the hackathon ones, which are not ported. Security-relevant ones are named here by number only; their details are in the local confidential blueprint.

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
| 4b | mentor, company, career lab; the organisation routes wave 3 left on Django (merge, transfer, import and template, karma routes, the protected routes, aliases) | Built: the organisation routes (b89bf5f), companies parts 1 and 2 and the career lab (159f261, b6179f8), mentors parts 1 and 2 (01e6301, a014768); parity in progress |
| 4c | interns, media content, muComics; the role grants (single, bulk, spreadsheet import and template) | Built: media content and muComics (45c97ed), interns parts 1 and 2 and the role grants (18ebf46, a84b82c); parity in progress |
| 4d | the rest of waves 0 to 2: share-profile, `rank/`, `permute/`, `qrcode-get/` ([ADR 0013](../adr/0013-keep-share-rank-permute-qrcode-routes.md)), `user-preferences/` and `userterm-approved/`, the five `register/` lookups (`lc/user-validation/`, `email-verification/`, `user-country/`, `user-state/`, `user-zone/`), `public/beat-test-count/` ([ADR 0027](../adr/0027-four-little-used-public-routes-kept.md)), push "send now" and the admin test push, the task CSV import, export and template, the IG CSV, achievements `bulk-claim/` | Built (f12efb0): 22 operations served, `PATCH user-preferences/` 405 (W2-REG-1); parity in progress. `cover-pic/` is ported but moves with wave 5's media module ([ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md)); `/api/schema/`, `/api/docs/` and `/api/redoc/` wait for the owner |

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
