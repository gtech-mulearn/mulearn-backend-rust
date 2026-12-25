# Profile (`crates/profile`)

The profile module serves the profile area of the dashboard and the app: a user's own profile and its edit form, public profiles by muid, karma logs, levels, social links, learner interest groups, the karma feed and the cover picture. It ports 21 of the 32 operations under Django's `api/dashboard/profile/urls.py`, and since wave 3 the two learner home operations of `api/dashboard/home/urls.py`, which show the profile's rank.

Routes are relative to `/api/v1/`. The access words (public, login, owner, public profile, role rule) are defined in [modules/README.md](../README.md#access-words-used-everywhere).

## Operations

| # | Method | Path | Access | Page |
|---|---|---|---|---|
| 1 | GET | `dashboard/profile/` | owner | [account.md](account.md) |
| 2 | PATCH | `dashboard/profile/` | owner | [account.md](account.md) |
| 3 | POST | `dashboard/profile/change-password/` | owner | [account.md](account.md) |
| 4 | PUT | `dashboard/profile/share-user-profile/` | owner | [account.md](account.md) |
| 5 | GET | `dashboard/profile/user-profile/` | owner | [profile.md](profile.md) |
| 6 | GET | `dashboard/profile/user-profile/{muid}/` | public profile | [profile.md](profile.md) |
| 7 | GET | `dashboard/profile/user-log/` | owner | [activity.md](activity.md) |
| 8 | GET | `dashboard/profile/user-log/{muid}/` | public profile | [activity.md](activity.md) |
| 9 | GET | `dashboard/profile/badges/{muid}` (no trailing slash) | public | [activity.md](activity.md) |
| 10 | GET | `dashboard/profile/get-user-levels/` | owner | [levels.md](levels.md) |
| 11 | GET | `dashboard/profile/get-user-levels/{muid}/` | public profile | [levels.md](levels.md) |
| 12 | GET | `dashboard/profile/user-level-feed/` | owner | [levels.md](levels.md) |
| 13 | GET | `dashboard/profile/socials/` | owner | [socials.md](socials.md) |
| 14 | GET | `dashboard/profile/socials/{muid}/` | public profile | [socials.md](socials.md) |
| 15 | PUT | `dashboard/profile/socials/edit/` | owner | [socials.md](socials.md) |
| 16 | GET | `dashboard/profile/ig-edit/` | owner | [interests.md](interests.md) |
| 17 | PATCH | `dashboard/profile/ig-edit/` | owner | [interests.md](interests.md) |
| 18 | GET | `dashboard/profile/karma-feed/` | public | [feed.md](feed.md) |
| 19 | GET | `dashboard/profile/cover-pic/` | owner | [cover.md](cover.md) |
| 20 | POST | `dashboard/profile/cover-pic/` | owner | [cover.md](cover.md) |
| 21 | DELETE | `dashboard/profile/cover-pic/` | owner | [cover.md](cover.md) |
| 22 | GET | `dashboard/home/learner/summary/` | owner (wave 3) | [home.md](home.md) |
| 23 | GET | `dashboard/home/learner/streak/` | owner (wave 3) | [home.md](home.md) |

The rank, percentile and karma breakdown on profiles are built by `karma.rs`, which has no routes of its own: see [karma.md](karma.md).

The three `cover-pic/` operations are ported and tested, but nginx keeps sending them to Django until covers move to the R2 media worker ([ADR 0015](../../adr/0015-covers-move-to-r2-media-worker.md)).

No route is gated by a role. Roles change the content of some answers only (profiles, rank, the karma breakdown), and `PATCH ig-edit/` writes role links. Each page has a **Roles** section. The role catalogue is in [roles/](../../roles/README.md).

## Not ported

These Django operations stay on Django. nginx keeps sending them there.

| Method | Path | Django view | Why |
|---|---|---|---|
| GET | `dashboard/profile/share-user-profile/` | `ShareUserProfileAPI.get` | Kept on Django and ported with fixes in a late wave ([ADR 0013](../../adr/0013-keep-share-rank-permute-qrcode-routes.md)). |
| GET | `dashboard/profile/share-user-profile/{uuid}/` | `ShareUserProfileAPI.get` | ADR 0013. Latent bug B9. |
| PUT | `dashboard/profile/share-user-profile/{uuid}/` | `ShareUserProfileAPI.put` | ADR 0013. |
| GET | `dashboard/profile/rank/{muid}/` | `UserRankAPI` | ADR 0013. Latent bug B10. |
| GET | `dashboard/profile/permute/{muid}/` | `UserPermuteAPI` | ADR 0013. Latent bug B10. |
| GET | `dashboard/profile/qrcode-get/{uuid}/` | `QrcodeRetrieveAPI` | ADR 0013. |
| GET | `dashboard/profile/user-preferences/` | `UserPreferencesAPI.get` | Wave 2 (learner core). |
| PATCH | `dashboard/profile/user-preferences/` | `UserPreferencesAPI.patch` | Wave 2. |
| GET | `dashboard/profile/userterm-approved/{muid}/` | `UsertermAPI.get` | Wave 2. |
| POST | `dashboard/profile/userterm-approved/{muid}/` | `UsertermAPI.post` | Wave 2. |

`PUT share-user-profile/` (no uuid), the privacy toggle, is a different route and is ported ([account.md](account.md)).

## Source files

All in `crates/profile/src/`.

| File | What it holds |
|---|---|
| `lib.rs` | The router (`router`) and `ProfileState`: the shared `Core`, the leaderboard snapshot, and the two caches. |
| `users.rs` | Lookups shared by every route: the active-user filter, the user-row lock, the public-profile check, role links, level order and the interest-group limit. Documented in [profile.md](profile.md#shared-lookups-usersrs). |
| `account.rs` | `GET ""` (edit form), `POST change-password/`, `PUT share-user-profile/`. |
| `account/edit.rs` | `PATCH ""`: validation with DRF's messages, and the transaction that applies it. |
| `profile.rs` | `GET user-profile/` and `GET user-profile/{muid}/`. |
| `karma.rs` | The karma breakdown, rank and percentile of one profile. No routes. |
| `activity.rs` | `GET user-log/`, `GET user-log/{muid}/`, `GET badges/{muid}`. |
| `levels.rs` | The level catalogue, `GET get-user-levels/`, `GET get-user-levels/{muid}/`, `GET user-level-feed/`. |
| `socials.rs` | `GET socials/`, `GET socials/{muid}/`, `PUT socials/edit/` and the 20-karma award for a first link (through `tasks::karma`). |
| `interests.rs` | `GET ig-edit/` and `PATCH ig-edit/`: learner interest groups and the role links named after them. |
| `feed.rs` | `GET karma-feed/`: last month's top user and top college. |
| `cover.rs` | `GET`, `POST`, `DELETE cover-pic/`: the cover file on disk. |
| `home/mod.rs` | The learner home and its 401 for an account gone meanwhile. |
| `home/summary.rs` | `GET dashboard/home/learner/summary/`. |
| `home/streak.rs` | `GET dashboard/home/learner/streak/` and the streak rule. |

## Writes lock the user row first

Every write that changes more than one of a user's rows opens a transaction and first runs `SELECT id FROM user WHERE id = ? FOR UPDATE` (`users::lock`, `crates/profile/src/users.rs:18`). Two writes by the same user then queue instead of deadlocking. Writes by different users do not contend ([ADR 0017](../../adr/0017-lock-user-row-in-profile-writes.md)).

| Route | Rows it changes |
|---|---|
| `PATCH ""` | `user`, and the user's Community links in `user_organization_link` |
| `PUT socials/edit/` | `socials`, `karma_activity_log`, `wallet` |
| `PATCH ig-edit/` | `user_ig_link`, `user_ig_lvl_link`, `user_role_link` |

`POST change-password/` and `PUT share-user-profile/` each update one row and take no lock. The cover routes write files, not rows. Any new profile write must take the same lock first.

## State and caches

`ProfileState` (`lib.rs`) holds:

| Field | What | Freshness |
|---|---|---|
| `core` | Pool, token checks, picture store, webhook queue, Django's cache connection | n/a |
| `boards` | The leaderboard's ranked snapshot, shared with the leaderboard routes | Rebuilt every 60 s ([ADR 0016](../../adr/0016-sixty-second-freshness.md)). Profile rank and percentile come from it. |
| `catalogue` | Every level and every levelled task | 60 s, one entry |
| `karma_feed` | The serialized karma feed, per month | 1 hour, up to 4 entries |

Everything else is read live on each request.

## Changes from Django

Each page lists its own changes. The wave 3 and 4 ones, by number:

| Number | Change |
|---|---|
| W3-ENH-11 | The learner streak ends today or yesterday and counts approved days only; weekly karma sums approved logs only ([home.md](home.md)). |
| W3-ENH-12 | The learner home's rank is the profile rank ([home.md](home.md)). |
| W3-ENH-13 | The learner home's job count counts the postings `public/jobs/` lists ([home.md](home.md)). |
| W4-LC-10 | Social-link karma goes through the shared karma helper `tasks::karma` ([socials.md](socials.md)). |

## Depends on

`platform` (envelope, auth, forms, passwords, pictures, webhooks), `leaderboard` (the snapshot, `WalletKey`), `tasks` (the karma helper), sqlx, moka, redis (one Django cache key), uuid.

## Tests

- Integration tests on the local test database: `crates/server/tests/api/profile_read.rs` (4 tests), `profile_home.rs` (4), `profile_write/` (10: `account.rs`, `interest_groups.rs`, `socials_and_covers.rs`), `concurrency.rs` (3). Each page lists the ones that pin its behaviour.
- Unit tests and doc-tests inside the crate.
- Parity requests and rules for every operation in `tools/parity.py` ([ADR 0009](../../adr/0009-ab-parity-harness.md)).
