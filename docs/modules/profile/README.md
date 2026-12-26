# Profile (`crates/profile`)

The profile module serves the profile area of the dashboard and the app: a user's own profile and its edit form, public profiles by muid, karma logs, levels, social links, learner interest groups, the karma feed and the cover picture. It ports every working operation under Django's `api/dashboard/profile/urls.py` (31 of 32; `PATCH user-preferences/` failed on every call and answers 405), and since wave 3 the two learner home operations of `api/dashboard/home/urls.py`, which show the profile's rank.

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
| 24 | GET | `dashboard/profile/share-user-profile/` | login (wave 4d) | `share.rs` |
| 25 | GET | `dashboard/profile/share-user-profile/{uuid}/` | login (wave 4d) | `share.rs` |
| 26 | PUT | `dashboard/profile/share-user-profile/{uuid}/` | owner (wave 4d) | `share.rs` |
| 27 | GET | `dashboard/profile/qrcode-get/{uuid}/` | public (wave 4d) | `share.rs` |
| 28 | GET | `dashboard/profile/rank/{muid}/` | public profile (wave 4d) | `card.rs` |
| 29 | GET | `dashboard/profile/permute/{muid}/` | public profile (wave 4d) | `card.rs` |
| 30 | GET | `dashboard/profile/userterm-approved/{muid}/` | owner (wave 4d) | `terms.rs` |
| 31 | POST | `dashboard/profile/userterm-approved/{muid}/` | owner (wave 4d) | `terms.rs` |
| 32 | GET | `dashboard/profile/user-preferences/` | login (wave 4d) | `terms.rs` |

The rank, percentile and karma breakdown on profiles are built by `karma.rs`, which has no routes of its own: see [karma.md](karma.md).

The three `cover-pic/` operations are ported and tested; with the media worker set they store covers in R2 ([ADR 0015](../../adr/0015-covers-move-to-r2-media-worker.md)). nginx keeps sending them to Django until the owner switches them.

No route is gated by a role. Roles change the content of some answers only (profiles, rank, the karma breakdown), and `PATCH ig-edit/` writes role links. Each page has a **Roles** section. The role catalogue is in [roles/](../../roles/README.md).

## Sharing, cards and terms (wave 4d)

Ported as [ADR 0013](../../adr/0013-keep-share-rank-permute-qrcode-routes.md) plans them.

- `GET share-user-profile/` answers the caller's `{is_public, profile_url}`. `GET share-user-profile/{uuid}/` answers the profile's QR code as a PNG drawn in memory (`platform::qr`, `platform::png`); the code holds `{FR_DOMAIN_NAME}/profile/{muid}`. The caller's own code is always shown; anyone else's only for a public profile of an active user. `PUT share-user-profile/{uuid}/` is the privacy toggle for the caller's own uuid only (403 "You can only change your own profile's sharing."). `qrcode-get/{uuid}/` answers `{profile_pic}`.
- `rank/{muid}/` answers `{full_name, role, rank, karma, interest_groups}` and `permute/{muid}/` answers `{full_name, user_domains, college_name}`, both for a public profile of an active user ("Invalid muid", "Private Profile"; `permute/` keeps "No user data available" for an unknown muid). The rank is the leaderboard snapshot's, as on profiles.
- `userterm-approved/{muid}/` takes the caller's own muid only (403 "You can only manage your own user terms."). POST sets the one terms column; GET says whether the terms are approved.
- `user-preferences/` answers Django's `{domains, endgoals, orgs: [{id, name}]}`. `PATCH` answers 405.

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
| `cover.rs` | `GET`, `POST`, `DELETE cover-pic/`: the cover in R2 through the media worker, or the file on disk without it. |
| `share.rs` | `GET share-user-profile/`, `GET` and `PUT share-user-profile/{uuid}/`, `GET qrcode-get/{uuid}/`. |
| `card.rs` | `GET rank/{muid}/` and `GET permute/{muid}/`. |
| `terms.rs` | `GET` and `POST userterm-approved/{muid}/`, `GET user-preferences/`. |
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
| B9 | The share QR code holds the profile's link, is drawn in memory and is the answer, shown only for the caller's own or a public profile. Django encoded the caller's id, fetched a logo over the network, wrote the image to the media folder and 500ed on a missing settings row. |
| ADR 0013 | `GET share-user-profile/` answers the caller's `{is_public, profile_url}`; `PUT share-user-profile/{uuid}/` toggles the caller's own profile and answers 403 for another uuid. Django answered 500 to both. |
| B10 | `rank/` and `permute/` check `is_public`; `rank/` answers for a user with no wallet (karma 0, rank `null`) and lists verified role titles and active learner groups; `permute/` takes the oldest College link. |
| W2-REG-1 | `PATCH user-preferences/` answers 405; Django's crashed on every call. |
| W2-REG-11 | `POST userterm-approved/` sets the one terms column (Django saved the whole settings row, losing other columns written meanwhile); `GET` answers 200 whether or not the terms are approved. |

## Depends on

`platform` (envelope, auth, forms, passwords, pictures, webhooks), `leaderboard` (the snapshot, `WalletKey`), `tasks` (the karma helper), sqlx, moka, redis (one Django cache key), uuid.

## Tests

- Integration tests on the local test database: `crates/server/tests/api/profile_read.rs` (4 tests), `profile_home.rs` (4), `profile_write/` (10: `account.rs`, `interest_groups.rs`, `socials_and_covers.rs`), `concurrency.rs` (3), `profile_share.rs` (3). Each page lists the ones that pin its behaviour.
- Unit tests and doc-tests inside the crate.
- Parity requests and rules for every operation in `tools/parity.py` ([ADR 0009](../../adr/0009-ab-parity-harness.md)).
