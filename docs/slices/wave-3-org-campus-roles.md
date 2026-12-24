# Wave 3: organisations, campus and roles

- Status: **in progress** (started 2026-12-25). Discovery and the blueprint were done on 2026-12-25. The owner asked for the wave to go ahead overnight, so every question was answered with its recommended default; the owner reviews them (see [Decisions](#decisions)).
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

### Stays on Django

- Role grants (single, bulk and the spreadsheet import) and their template: they also run intern onboarding, mentor scopes and company staff grants, which move in a later wave.
- Organisation merge, transfer, import and its template, the organisation karma routes, the two protected organisation routes, and organisation route aliases nobody calls.

## Drift since wave 2

Six commits in `api/common`: the new paginated `public/enablers/` list (ported in this wave) and a hiring count on the landing-stats websocket, which stays on Django. `public/global-count/` did not change.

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
