# Migration slices

The backend moves to Rust in waves. Each wave is a slice of related routes, with the same steps:

1. **Discovery.** Walk Django's URL resolver for the wave's routes, find every caller in the dashboard, the app and the other repositories, read each handler, EXPLAIN its heavy queries, and log every latent bug.
2. **Blueprint.** Crates and modules, a mapping from Django code to Rust code, the test and parity plan, the benchmark plan, and questions for the product owner. Security findings go into a local confidential blueprint, never into this repository.
3. **Port.** One crate per domain, following the [module checklist](../modules/README.md#checklist-for-a-new-module).
4. **Verify.** Unit, property and integration tests; A/B parity against Django on local database copies ([ADR 0009](../adr/0009-ab-parity-harness.md)); the per-operation benchmark ([performance](../performance/README.md)); a PGO rebuild.
5. **Cut over.** nginx sends the wave's routes to Rust, one group at a time ([cutover-and-rollback.md](../operations/cutover-and-rollback.md)).

## Waves

| Wave | Domains | Ops | Status | Doc |
|---|---|---|---|---|
| 0 | auth proxies, leaderboard, 21 profile operations | 34 | Done 2026-12-17 | [wave-0-auth-profile-leaderboard.md](wave-0-auth-profile-leaderboard.md) |
| 1 | public, calendar, top100, app, location, college, community-partner, coupon | 85 | Done 2026-12-19 | [wave-1-public-reads.md](wave-1-public-reads.md) |
| 2 | user, task, ig (including the new IG tasks), achievement, notification, push, register; the rest of profile (preferences, terms, account DELETE as a soft delete) | 185 | Done 2026-12-24 | [wave-2-learner-core.md](wave-2-learner-core.md) |
| 3 | organisation, campus, zonal, district, affiliation, roles, enabler, home | 179 | Done 2026-12-25 | [wave-3-org-campus-roles.md](wave-3-org-campus-roles.md) |
| 4 | learningcircle, events, mentor, company, intern, manage-interns, projects, problem-statements, career-lab, skill, category, channels, feature, referral, media-content, muComics; hackathon retired ([ADR 0035](../adr/0035-hackathon-module-retired.md)); and every route waves 0 to 3 left on Django | 562 | Done 2026-12-26 | [wave-4-learning-events-careers.md](wave-4-learning-events-careers.md) |
| 5 | dynamic-management, karma-voucher, error-log, task-report, discord-moderator, url-shortener, integrations, media, protected, donate | 116 | 5a done 2026-12-26; 5b in progress | [wave-5-admin-integrations.md](wave-5-admin-integrations.md) |
| Late | share-user-profile GET ×2 and PUT-by-uuid, rank, permute, qrcode-get | 6 | Kept on Django ([ADR 0013](../adr/0013-keep-share-rank-permute-qrcode-routes.md)); ported in wave 4d (owner, 2026-12-25) | |
| Retired | Launchpad (deprecated) | 52 | Not ported | |
| Not API | the media file route and the API root | 2 | | |
| **Total** | | **1,217** | | |

Background jobs (14 Celery modules) stay on Python until wave 5, then move to a `worker` binary that uses the same crates. The leaderboard cron is already replaced by the in-process snapshot refresher.

## Latent bug numbering

Wave 0 bugs are `B1` to `B25`. Wave 1 uses `W1-B<k>`, for example `W1-B6`. Wave 2 numbers per area: `W2-REG-<k>`, `W2-USR-<k>`, `W2-TSK-<k>`, `W2-IGA-<k>`, `W2-NTF-<k>`; wave 3 likewise: `W3-ORG-<k>`, `W3-CMP-<k>`, `W3-ZD-<k>`, `W3-ROL-<k>`, `W3-ENH-<k>`. Wave 4: `W4-LC-<k>`, `W4-EVT-<k>`, `W4-HCK-<k>`, `W4-MEN-<k>`, `W4-COM-<k>`, `W4-CAR-<k>`, `W4-INT-<k>`, `W4-PRJ-<k>`, `W4-CAT-<k>`, `W4-MED-<k>`, `W4-MUC-<k>`, `W4-NTF-<k>` (notification dispatch). Security findings that are still open in Django appear here only as a number and the word "fixed". Their details are in the local confidential blueprint of each wave.
