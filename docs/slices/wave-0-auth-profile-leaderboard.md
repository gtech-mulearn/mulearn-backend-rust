# Wave 0: auth proxies, profile and leaderboard

The first slice moved to Rust: the four login and token routes, seven public leaderboards and 21 profile operations. 32 operations in all, on 28 paths. Two more boards (Wadhwani) were ported and then dropped when the programme ended ([ADR 0020](../adr/0020-wadhwani-is-retired.md)). It is done: tested, checked against Django request by request, and benchmarked. The routes it left on Django moved later (account DELETE in wave 2, the share, rank, permute and QR routes in wave 4d); only `cover-pic/` waits, for the R2 media worker (see [Cutover status](#cutover-status)).

## Scope

| Module | Ops | Page | Access |
|---|---|---|---|
| identity (proxies to the authserver) | 4 | [modules/identity](../modules/identity/README.md) | public |
| leaderboard | 7 | [modules/leaderboard](../modules/leaderboard/README.md) | public |
| profile | 21 | [modules/profile](../modules/profile/README.md) | 15 login (own data), 6 public |

Every route, its access and how roles change its answer are listed in [permission-matrix.md, part 1](../roles/permission-matrix.md#1-routes-served-by-rust-waves-0-to-3-and-sub-wave-4d).

Not ported, and why:

| Route | Reason |
|---|---|
| `DELETE dashboard/profile/` | Becomes a soft delete in wave 2 ([ADR 0012](../adr/0012-account-deletion-is-soft-delete.md)) |
| share-profile `GET` ×2 and `PUT` by uuid, `rank/`, `permute/`, `qrcode-get/` | Kept on Django, then ported with fixes in wave 4d ([ADR 0013](../adr/0013-keep-share-rank-permute-qrcode-routes.md)) |
| preferences, terms and the other profile routes | Wave 2; `user-preferences/` and `userterm-approved/` in wave 4d |

## What changed from Django

Every difference is a logged bug, fixed in Rust, and classed INTENDED by a parity rule that rechecks the data behind it ([ADR 0003](../adr/0003-fix-dont-copy.md)).

| Bug | What was wrong in Django | Rust |
|---|---|---|
| B1 | A missing wallet row crashed the profile | No wallet counts as karma 0 |
| B2 | A missing `user_settings` row crashed five endpoints | A missing row means private |
| B3 | An unknown muid crashed `user-profile` | 400 `Invalid muid`, like the sibling routes |
| B4 | The karma feed's "top college" counted any organisation | The monthly college board's rule, UTC month |
| B5 | The monthly student board counted unapproved karma | Approved karma only ([ADR 0011](../adr/0011-monthly-board-counts-approved-karma.md)) |
| B6 | Ties reshuffled between requests; suspended mentors were listed | An `id` tiebreak everywhere; suspended users left out |
| B7 | Search folded accents and case differently per board | One folding function |
| B8 | Month boundaries used naive local time | UTC half-open month |
| B9, B10, B11 | Security | Fixed when the routes were ported: B11 in wave 2 (ADR 0012), B9 and B10 in wave 4d (ADR 0013) |
| B12 | Security | Fixed |
| B13 | An email or mobile shared with a suspended account gave a 500 | The uniqueness check counts every account |
| B14 | A cleared mobile was stored as `""` and broke the unique index | Stored as `NULL` |
| B15 | Social-link karma could be awarded twice by parallel saves | One transaction with the socials row locked |
| B16 | Badges counted logs before review | Approved logs only |
| B17 | Wadhwani boards counted duplicate memberships | Fixed, then not ported: the boards were retired (ADR 0020) |
| B18 | Cover uploads | The upload is validated and written atomically |
| B19 | ig-edit ran as many separate statements | One transaction |
| B20 | `pageIndex` 0 or below returned the last page | Page 1 |
| B21 | Three lists had no `ORDER BY` | Sorted |
| B22 | change-password gave a 500 for accounts without a password | 400 `Current Password is incorrect` |
| B23 | Security | Fixed |
| B24 | Parallel profile writes by one user deadlocked (69% 500s at 16 at once) | Every write locks the user row first ([ADR 0017](../adr/0017-lock-user-row-in-profile-writes.md)) |
| B25 | Passwords were trimmed, with no minimum length | Stored as typed, at least 8 characters that are not all whitespace ([ADR 0014](../adr/0014-passwords-are-not-trimmed.md)) |

Details of the security fixes are in the local confidential blueprint. They are not described here because Django still serves those routes.

## Decisions taken in this wave

| ADR | Decision |
|---|---|
| [0011](../adr/0011-monthly-board-counts-approved-karma.md) | The monthly student board counts approved karma only |
| [0012](../adr/0012-account-deletion-is-soft-delete.md) | Account deletion becomes a soft delete |
| [0013](../adr/0013-keep-share-rank-permute-qrcode-routes.md) | Keep the share-profile, rank, permute and QR routes for now |
| [0014](../adr/0014-passwords-are-not-trimmed.md) | Passwords are not trimmed |
| [0015](../adr/0015-covers-move-to-r2-media-worker.md) | Cover pictures move to the R2 media worker |
| [0016](../adr/0016-sixty-second-freshness.md) | Up to 60 s staleness is acceptable for boards and ranks |
| [0017](../adr/0017-lock-user-row-in-profile-writes.md) | Every profile write locks the user row first |
| [0018](../adr/0018-request-id-on-every-request.md) | Every request carries a request id, end to end |
| [0019](../adr/0019-cors-and-security-headers-as-django.md) | Answer CORS and send the security headers exactly as Django does |
| [0020](../adr/0020-wadhwani-is-retired.md) | The Wadhwani programme is retired: its routes are not ported |
| [0021](../adr/0021-permissions-named-in-code-roles-as-data-later.md) | Check named permissions, not role titles; editable roles after the migration |

## Verification

**Tests.** 130 tests: unit, property (`proptest`), doc and integration. The integration tests run the whole router against `mu_test`, with fakes for the authserver and the Discord webhook ([running-tests.md](../operations/running-tests.md)). Line coverage 96.0 %, region coverage 92.3 % (`server/src/main.rs` excluded). `clippy --all-targets -D warnings` (pedantic) is clean and `unsafe_code` is forbidden.

**Parity.** Five request seeds against Django `dev` on two identical copies of `mu_parity`, reads and writes, with the rows each write leaves and the Discord messages each server sends ([parity.md](../operations/parity.md)):

| Seeds | Requests | MATCH | INTENDED | REGRESSION |
|---|---|---|---|---|
| 5 | 1,345 | 1,146 | 199 | 0 |

The INTENDED answers come from rules B1–B7, B12, B14, B16, B20–B22, B25 and the accepted differences D1 and D2. This run used the release binary and compared the CORS and security headers too ([ADR 0019](../adr/0019-cors-and-security-headers-as-django.md)). Earlier runs also passed with 0 regressions: 1,335 requests before the browser cases replaced the Wadhwani boards, and 1,325 requests on the PGO binary before B23 and B25 landed.

**Benchmarks.** On a Ryzen 5 5500U, against Django `dev` under gunicorn on the same MySQL copy ([benchmarks.md](../operations/benchmarks.md), [performance](../performance/README.md)):

| Stage | Wall time of the fixed workload | Peak RSS |
|---|---|---|
| Django `dev` (legacy baseline) | 567.3 s | 2,361 MB |
| Rust, safe first port | 17.1 s | 143 MB |
| Rust, column layout for boards | 5.2 s | |
| Rust, fat LTO | 4.16 s | |
| Rust, fat LTO + PGO | 4.02 s | 47.8 MB |

That is 141× faster on the workload. Per operation, at 16 concurrent clients, throughput gains run from about ×2 (the authserver proxies, which wait on the upstream, and change-password, bound by 600,000 PBKDF2 iterations) to over ×10,000 (paged and searched student boards, which Django ranked with a window query on every request). The geometric mean over 36 operations is ×30.7 (×31.3 over 38 before the two Wadhwani boards were dropped). The [performance page](../performance/README.md) has every operation, module and function.

## Cutover status

| Group | Status |
|---|---|
| Identity proxies, leaderboards, profile reads | Ready |
| Profile PATCH, socials edit, share, ig-edit, change-password | Ready |
| `cover-pic/` (GET, POST, DELETE) | Stays on Django until covers move to R2 ([ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md)). The dashboard must add the media host to `next.config.ts` `remotePatterns` first. |
| Account DELETE | Served since wave 2; moves when a client sends the new flow ([accounts/delete.md](../modules/accounts/delete.md#cutover)) |
| The six kept routes | Served since wave 4d (ADR 0013); ready |

The nginx map, the order and the rollback are in [cutover-and-rollback.md](../operations/cutover-and-rollback.md).

## Open questions found while documenting

1. `badges/{muid}` ignores the privacy switch, in Django and in Rust. Should a private profile hide its badges?
2. `user_settings.user_id` has no unique index (wallet and level links have one). The profile read picks the settings row without an order, so a user with two settings rows could get different privacy answers from different routes. No user on dev has two today.
3. The monthly college board includes suspended users, as Django does. Intended?
