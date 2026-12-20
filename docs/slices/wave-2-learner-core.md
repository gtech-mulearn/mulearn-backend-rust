# Wave 2: learner core (plan)

- Status: discovery and blueprint done on 2026-12-20. Six questions wait for the owner (see [Decisions](#decisions)); building starts after the answers.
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

**Stays on Django in this wave:** push campaign "send now" and the admin test push (they run in Celery and Firebase), task CSV import and export, and the base template download.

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

## Decisions

Six questions wait for the owner:

1. A Django-side fix for a password-reset flaw (by number in the confidential plan), ahead of Rust.
2. College membership from signup and Settings: verified at once, as today, or pending until a Campus Lead or Admin approves.
3. Admin "delete user": erasure (the soft delete of ADR 0012) or a ban.
4. User search: public, as today, or login only.
5. Which fields a per-IG lead may edit on their own IG (the owner ruled on 2026-12-19 that leads edit their IG's data).
6. Signup: port it as it is now, or only together with email verification (not yet merged in any repo).

The other recommendations in discovery are applied unless the owner objects.
