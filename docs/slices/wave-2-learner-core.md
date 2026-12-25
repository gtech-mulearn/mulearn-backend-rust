# Wave 2: learner core

- Status: **built and verified on 2026-12-24** (mulearn-rs `main`). Discovery and blueprint were done on 2026-12-20 and the owner answered the six questions the same day (see [Decisions](#decisions)). Every route of the scope is served by Rust; the few this wave left on Django (see "Stayed on Django") were ported in wave 4d. Results are under [Verification](#verification).
- Legacy: `mulearnbackend` `dev` at **beb30fd0**. Waves 0 and 1 were built against 61d7c949; the 21 commits between them are covered under [Drift](#drift-since-waves-0-and-1).
- Scope: 185 operations: `register/`, `dashboard/user/`, `dashboard/task/`, `dashboard/ig/` (including the new `dashboard/ig/tasks/`), `dashboard/achievement/`, `notification/`, `push/`, and the five profile operations left from wave 0 (account delete as a soft delete, [ADR 0012](../adr/0012-account-deletion-is-soft-delete.md); terms ×2; preferences ×2).

## Census

The route list comes from walking Django's URL resolver with every database and network connection refused (`tools/census.py`). The whole backend at beb30fd0 has 775 paths and 1,217 operations.

| Area | Ops | Read | Write | Public | Answer 500 on dev today | No caller in the workspace |
|---|---|---|---|---|---|---|
| register + profile | 27 | 19 | 8 | 17 | 1 (+6 for some inputs) | 10 |
| dashboard/user | 38 | 16 | 22 | 4 | 6 | 10 |
| task + IG tasks | 36 | 20 | 16 | 1 | 6 | 14 |
| dashboard/ig + achievement | 56 | 20 | 36 | 3 | 8 (+3 for the dashboard's own payloads) | 12 |
| notification + push | 28 | 9 | 19 | 0 | 0 (+2 for some inputs) | 0 |
| **Total** | **185** | **84** | **101** | **25** | **21** | **46** |

"No caller" means no code in the dashboard, the app, the Discord bot, the scheduler or the authserver calls the route. Nothing is retired before a production access-log check.

The legacy code (seven Django app folders without tests, plus `utils/task_verification.py`) has 44 files and 13,464 lines, with 8.4 % comments, a largest file of 1,636 lines and nesting up to 9 levels.

## Latent bugs

Discovery logged 165 latent bugs, numbered per area: `W2-REG-n` (register and profile), `W2-USR-n` (user), `W2-TSK-n` (task), `W2-IGA-n` (IG and achievement), `W2-NTF-n` (notification and push). As in earlier waves, each is fixed in Rust and shows as INTENDED in parity. Security-relevant ones are named here by number only.

The kinds that recur:
- Method and path pairs Django can never serve (the view method's arguments do not match the route): 21 always answer 500. Rust answers 405.
- Unknown ids and bad input answer 500. Rust answers 400.
- Several writes are not atomic, or race (task hashtags, IG membership, notification read receipts). Rust writes in one transaction under a row or named lock.
- Deletes that cascade into data other users own (task types, IGs, achievements). Rust refuses while the row is in use, as [ADR 0023](../adr/0023-location-delete-refused-while-in-use.md) does for locations.
- The unread notification badge does not count what the feed shows. Rust makes them agree.

## Architecture

| Crate | Owns |
|---|---|
| `notify` | notification feed, badge, broadcasts, push devices, preferences, campaigns (not their sending), push config, and the library other crates call to write a notification |
| `tasks` | task CRUD, task types, review and verification, IG tasks, task lists and dropdowns |
| `groups` | interest-group administration: CRUD, requests, lifecycle, membership, leads, mentors, impact projects |
| `achievements` | achievement catalogue, rules, issue and revoke, claims |
| `users` | admin user management, role and organisation verification, user search, organisation links |
| `accounts` | signup and its reference lists, Discord connect, account soft delete, terms, preferences |
| `identity` (exists) | adds forgot password and reset |

New platform pieces: an audit-log writer (`system_action_log`), a Celery message publisher (the workers stay on Python until wave 5, [ADR 0001](../adr/0001-rust-beside-django-route-by-route.md)), and capability grants for the "Push Notifications" capability.

**Stayed on Django in this wave** (all ported in wave 4d): push campaign "send now" and the admin test push (they run in Celery and Firebase), task CSV import and export, and the base template download; also the IG CSV, achievements `bulk-claim/`, five `register/` lookups and the profile preference and terms routes.

**Schema:** `db-scripts` alter 1.99 on the `rust-migration` branch (local, not deployed) adds the task audit actions and the five Cluster IG Lead roles. Today they exist only in a backend-side script. The same alter adds three unique keys the code already assumes, after a duplicate count.

## Build order

1. Prerequisites: alter 1.99, the platform pieces, a wave-2 seed layer for parity and benchmarks.
2. `notify`, because the other crates write notifications through it.
3. `tasks`.
4. `groups` and `achievements`.
5. `users` and password reset.
6. `accounts`, signup last.

Each step ends as in wave 1: tests, clippy, parity rules, benchmark, docs, commit.

## Drift since waves 0 and 1

- 21 commits, almost all inside wave 2: IG-lead task creation with Cluster-Lead verification, task review hardening, mentor IG links.
- The one change to ported behaviour: deleted tasks (`task_list.is_deleted`) are no longer listed in levels. The public levels list already skipped them (W1-B36). Profile levels now drop every deleted task, as Django does (commit f758002).
- Parity with Django at beb30fd0 (2026-12-20): 2,585 requests, 1,989 MATCH, 596 INTENDED, 0 REGRESSION.

## Verification

Run on 2026-12-24, at commit 52545d2 and later.

- **Tests:** 785 in the workspace (unit, property, doc and integration on `mu_test`), all passing; clippy with warnings denied, rustfmt, no source file over 400 lines. Hand mutants over the wave: 494 of 495 killed; the one left was equivalent (signup's undo is one cascading delete).
- **Design review:** after every route was built, a review of the whole wave found races, unbounded inputs and per-row round trips. Six fix batches followed (writes refuse accounts suspended or erased while they wait for the user's lock; notify, tasks, groups, achievements and users fixes such as W2-IGA-65..68 and W2-USR-38). One definition of an active account replaced 47 copies (`platform::db::ACTIVE`).
- **Parity:** Django and Rust ran side by side on two copies of the parity database (waves 0 and 2, seeds 1 to 5, reads then writes): 4,507 requests, 3,160 identical, 1,342 different only where a numbered bug was fixed (each difference checked by its own rule). The 5 regressions found were fixed in 337022e: an interest-group card named a suspended lead, and two rules missed ties and state carried over from earlier fixed writes. The PGO binary then ran the seed 5 reads again: 332 requests, 0 regressions.
- **Benchmarks:** the wave 2 GET workload on mu_bench (23 routes, 16 connections, [performance](../performance/README.md#wave-2-results)). Django takes 81.4 s and Rust 34.8 s on the release build; the geometric mean speed-up over the 23 routes is ×6.6. Idle memory is 1.3 GB for Django's workers and 85 MB for Rust. The PGO build ([`scripts/pgo_build.sh`](../../scripts/pgo_build.sh), trained on the wave 0, 1 and 2 mixes) is 6.6 % faster than the release build on the same routes (9.6 % on the cheap ones), at 65 MB idle and 135 MB peak; the total is unchanged at 35.0 s because the heavy routes wait on MySQL.
- **Found while verifying:**
  - MySQL answered "not suspended" through the `suspended_by` index, which holds a NULL for nearly every account, and so looked up every active user one by one. The active term is now written as one `COALESCE`, the same rows as a scan: the active count of 50,000 users dropped from 102 ms to 15 ms and the admin user list went from Django's speed to ×11.
  - The admin user search counted through a wallet join it never reads; it now joins only what its filters read, as Django's `count()` does.
  - The parity harness sent seed text (a name with an accent) without percent-encoding it; it now encodes what is not ASCII.
- **Slower than Django:** the organisation verification queue (×0.59). Rust leaves suspended accounts out of it (Django lists them), and the count then looks up the user of each of the 4,328 pending links: about 14 ms of MySQL a request. A narrow covering index gained nothing, so the schema is unchanged.
- **Slow on both:** the admin IG list (about 0.9 s on Rust, 1.3 s on Django), the admin user search and the user directory search (`LIKE '%…%'` over 50,000 accounts). They need a schema change (counts kept per IG, a full-text index) to go further, which is left for the owner to decide.
- **Before cutover:** db-scripts alters 2.00 and 2.01 (rust-migration branch) must run; the worker must have the [worker templates](../../worker_templates/README.md); `PROTECTED_API_KEY` must be in Rust's environment; the dashboard's email-verification branch must ship before Rust's signup.

## Decisions

The owner answered on 2026-12-20:

1. The password-reset flaw is fixed in Rust only; Django is not changed.
2. College membership from signup and Settings stays verified at once, as today.
3. Admin "delete user" is erasure through the soft delete of [ADR 0012](../adr/0012-account-deletion-is-soft-delete.md). The acting Admin is written to the audit log; the call refuses the Admin's own account and the system admin account. A ban or suspend action can come later as its own route.
4. User search stays public, as today.
5. A per-IG lead edits the content of their own IG: about, prerequisites, career opportunities, resources, top blogs, people to follow, office hours, thinktank, cover, icon and impact projects. They cannot change the name, code, category, status or leads. Mentors are chosen only from approved, active mentor records.
6. Signup is ported with passwords never trimmed ([ADR 0014](../adr/0014-passwords-are-not-trimmed.md)), the email check in code, a throttle and email verification: an account is created only after the person enters a 6-digit code sent to the address (hashed, single-use, expiring, rate-limited). Google signups count as verified. A changed email is unverified again.

The other recommendations in discovery are applied.
