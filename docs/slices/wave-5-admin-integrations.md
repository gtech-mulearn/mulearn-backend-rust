# Wave 5: admin tools, vouchers, links, donations, integrations, media and the worker

- Status: **built and verified on 2026-12-26**: 5a, 5b and 5c, then the PGO rebuild (mulearn-rs `main`; results under [Verification](#verification)). Discovery and blueprint were done on 2026-12-26.
- Legacy: `mulearnbackend` `dev` at **a36b53e6**, the same baseline as wave 4.
- Scope: 116 operations: `dashboard/dynamic-management/`, `dashboard/error-log/`, `dashboard/task-report/`, `dashboard/discord-moderator/`, `dashboard/karma-voucher/`, `url-shortener/`, `donate/`, `integrations/` (kkem, qseverse), `dashboard/media/`, `/muback-media/`; then the background jobs (30 Celery tasks, 18 beat entries) in a `mulearn-worker` binary.

## Census

The route list comes from walking Django's URL resolver with every database and network connection refused (`tools/census.py`).

| Area | Ops | Always fail on dev (405 in Rust) | Retired or done earlier | Ported | Sub-wave |
|---|---|---|---|---|---|
| dynamic management, error log, task report, discord moderator | 51 | 21 | 0 | 30 | 5a |
| karma voucher, URL shortener, donate | 41 | 16 | 0 | 25 | 5a |
| kkem, qseverse, media, wadhwani, protected | 24, and the media file route | 4 kkem pairs | wadhwani 5 ([ADR 0020](../adr/0020-wadhwani-is-retired.md)), protected 2 (wave 4b) | 13, and the file route | 5b |
| Celery | 30 tasks, 18 beat entries | n/a | 4 dead tasks | the live jobs | 5c |

## Latent bugs

Discovery logged 123 latent bugs, numbered per area: `W5-DYN-n` (dynamic management), `W5-ERR-n` (error log), `W5-TRP-n` (task report), `W5-DMO-n` (discord moderator), `W5-KV-n` (karma vouchers), `W5-URL-n` (short links), `W5-DON-n` (donations), `W5-KKM-n` (kkem), `W5-QSV-n` (qseverse), `W5-MDA-n` (media) and `W5-CEL-n` (background jobs). Each module README lists its own, with the rule Rust follows.

The kinds that recur:
- Method and path pairs Django can never serve: Rust answers 405.
- Admin writes with no audit row: capability grants and revokes, log clears, task report status changes, voucher and link writes each write one (`system_action_log`, alter 2.08).
- Numbers and texts with no bounds: karma, lengths, file sizes and row counts are checked, with Django's error texts.
- Public routes with no limit and outbound calls with no timeout: each donate route has a per-client limit, and Razorpay is called through `core.http` with timeouts.
- Mail sent inside the request: the voucher and receipt mails are queued after the commit, for the wave 5 worker.

## Decisions

The owner's standing instructions apply: every working route is ported with its fixes, the pairs Django always fails on answer 405, and nothing stays on Django. Every question in the discovery files takes its recommended answer, listed for the owner's review:

| Question | Answer taken |
|---|---|
| Error log after Django | Rust serves the pages from the same log folder (`LOGGER_DIR_PATH`); Sentry replaces them at the end of the migration |
| Who reads the logs | The three roles keep reads; only Admins clear; only `error`, `request` and `root` are served, size-capped |
| Capability grants on learner roles | New grants naming `Student` or an interest group's member role are refused; existing grants keep working |
| The dynamic-management dropdowns | Admins only (`capability.manage`) |
| Task report | Its two working operations are ported (the list no longer fails once a row exists) |
| Voucher mails | Queued after the commit, also after an edit that moves a voucher |
| Voucher import | Each row has its own outcome; at most 1,000 rows and 5 MB; duplicate rows in a file are refused |
| Voucher codes | Allocated under one lock from the day's highest code; `UNIQUE(code)` (alter 2.08) |
| Donation verify | One donation per payment id (`UNIQUE(payment_id)`, alter 2.08); a repeat answers the stored receipt |
| Recurring charges after the first, bank transfer review | Not built, as today |

## Sub-waves

| Sub-wave | Domains | Status |
|---|---|---|
| 5a | admin tools (dynamic management, error log, task report, discord moderator), short links, karma vouchers, donations; shared first: capability writes, 7 permissions and 12 audit actions in `platform` (497e7b8) | Built: vouchers and donate (c7b0afd), admin and links (37b7a20); verified ([results](#sub-wave-5a-results)) |
| 5b | integrations (kkem, qseverse); `media/`, `/muback-media/`, media grants and covers on R2 ([ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md)) | Done: integrations (db1653b), media (e0d897c); parity and benchmark verified ([results](#sub-wave-5b-results)) |
| 5c | the `mulearn-worker` binary: Celery's queue and schedule, then each job in turn | In progress: scaffold (e79dc04), the scheduled database jobs (a719c20), mail, Discord onboarding, push and the poster fetch (930dfaf); their job parity next |

## Verification

Each sub-wave, like waves 1 to 4: unit, property and API tests for every function; hand mutants; A/B parity against Django on local database copies (seeds 1 and 2), with one INTENDED rule per numbered bug; the per-route benchmark with its seed layer. The PGO rebuild runs once, after 5c.

### Sub-wave 5a results

- **Built:** 4 crates, 55 operations: `admin` (30, and the patch route without its slash), `links` (9), `vouchers` (11), `donate` (5), plus 37 pairs that answer 405 because Django always failed on them. `platform::pdf` draws the donation receipt with no new dependency; jobs only the Rust worker runs go on its own list (`mulearn-rs`).
- **Tests:** 2,660 pass in the full suite after both lanes merged (clippy clean, every file at most 400 lines).
- **Mutants:** 100 of 100 hand mutants killed: admin 38, links 29, vouchers 17, donate and the PDF writer 16; the shared platform piece 25 of 25.
- **Parity:** all seven 5a areas on the merged build (6d92155), seeds 1 and 2: 291 requests a seed, 154 MATCH, 137 INTENDED under 45 rules, 0 REGRESSION. No request reaches Razorpay or any outside host (test keys, a dead proxy). The lanes' own runs found one difference to catalogue (W5-URL-11) and one to fix (a non-ASCII subscription signature now gets Django's text).
- **Benchmark:** 14 GET routes on the 5a seed layer: Django 114.6 s, Rust 7.2 s (release), ×7.3 per route as a geometric mean, 67 MB idle and 169 MB peak against 1,328 and 2,164 MB. The voucher export gains ×215. The discord moderator's counts and leaderboard (×1.7, ×2.1) wait on MySQL on both servers. The link analytics was ×0.85 in the first run and is ×3.1 since Rust counts the clicks in memory. The PGO build: Rust 6.8 s, ×8.1, 44 and 151 MB ([performance](../performance/README.md#wave-5-results)).

### Sub-wave 5b results

- **Built:** `integrations` (11 operations: KKEM links, login, partner reads; QSeverse credentials) and media (`media/uploads/`, the worker's `complete/` and `resolve/`, `/muback-media/`, covers on R2 when the five `MEDIA_*` settings are set; [ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md)). Erasing an account turns its R2 cover private, so the worker stops serving it while support can still restore it.
- **Tests:** 2,790 pass after integrations merged; the API suite passes 804 of 804 after media merged.
- **Mutants:** integrations 27 of 27, media 31 of 31.
- **Parity (integrations):** `kk` and `qs` on db1653b, seeds 1 and 2: 112 requests a seed, 48 and 47 MATCH, 64 and 65 INTENDED, 0 REGRESSION. KKEM and QSeverse are local fakes on both servers (test keys; nothing leaves the machine). A corrupted Rust copy gives 14 REGRESSION, so the rules do not hide a real difference. Not compared: the mails, the 30-second KKEM timeout, and an authserver reply without `statusCode` (Rust reports the login service as failing; the real authserver always sends one).
- **Parity (media):** `mu` (uploads), `mw` (the worker's `complete/` and `resolve/`), `mf` (`/muback-media/`), `cv` (covers with media on) on a719c20, seeds 1 and 2: 113 requests a seed, 90 MATCH, 23 INTENDED, 0 REGRESSION. Both servers get one P-256 test key made for the run and a media-worker fake that verifies each grant; covers going to R2 are INTENDED under ADR 0015. A corrupted Rust copy gives 24 REGRESSION. The run found one fix: a link inside the media root is served under its own name and type, as Django serves it.
- **Parity (all of wave 5 together):** every 5a, `kk`, `qs` and media area, seeds 1 and 2: 516 requests a seed, 292 MATCH, 224 INTENDED, 0 REGRESSION.
- **Benchmark:** 11 GET routes on the 5b seed layer: Django 30.3 s, Rust 7.0 s (release), ×4.3 per route as a geometric mean, 57 MB idle and 91 MB peak against 1,327 and 2,119 MB. The worker's `resolve/` gains ×9.6 and the KKEM member list ×3.2 (610 ms of CPU a request on Django, 17 ms on Rust). The one slower route is a 1 MiB PDF (×0.58, the same CPU on both): gunicorn sends files with `sendfile`. Files up to 256 KiB are now read whole, larger ones streamed. The PGO build: Rust 5.4 s, ×4.9, 41 and 75 MB; the PDF ×0.65 ([performance](../performance/README.md#sub-wave-5b)).

### Sub-wave 5c results

- **Built:** the `mulearn-worker` scaffold (e79dc04), 15 scheduled database jobs and the bulk achievement check (a719c20), `media_cleanup` (0d0997a); then the queue-served jobs (930dfaf): `send_email` and the two mails Rust queues since 5a, Discord onboarding, the push family and the poster fetch, with `MULEARN_RS_WORKER_TASKS` moving a Django task to the worker by name. Every scheduled job is off until named in `MULEARN_RS_WORKER_SCHEDULE`; `mulearn-worker run <job> --dry-run` runs one once and keeps nothing.
- **Tests and mutants:** the suite passes 2,889 after the database jobs merged; mutants 61 of 63 (the two survivors are explained in the worker README) and `media_cleanup` 40 of 40. After the queue-served jobs merged, the suite passes 3,064 (API 804); their mutants 64 of 64.
- **Job parity:** each job runs on two fresh copies of the parity database with the same planted rows for each seed (expired uploads, stale applications and grants, ended events, intern deadlines, old push logs, rows on both sides of the 48-hour notification window): Django's task through `apply()` on one, `mulearn-worker run` on the other, then every table the job touches is compared (`scripts/job_parity.sh`, `tools/jobparity/`). Seeds 1 and 2: 8 jobs MATCH, 7 INTENDED, 0 REGRESSION; a corrupted Rust copy is reported. The two authserver jobs are not compared (they call another service). Found on the way: Django's intern task deadline job stops at the first task whose assignee no longer exists; Rust skips such tasks. The queue-served jobs have their own run (`tools/jobparity/run_y.py`): Django's task through `apply()` (the campaign and engagement chains followed), the same message on a worker's private queue for Rust, every outside service a local fake (an SMTP sink per side; Discord, FCM and its token endpoint on 127.0.0.1), and the mail and calls compared with the rows. Seeds 1 and 2: 11 MATCH, 6 INTENDED (W5-CEL-1, -2, -7, -9, engagement), 0 REGRESSION; the receipt and voucher mails (Rust only) pass their checks; a corrupted Rust copy is reported. The poster fetch is compared on a refused URL only: both sides refuse loopback addresses, so neither can reach a local image server.

### PGO rebuild

- **Build:** `scripts/pgo_build.sh` gained a third training run, on a copy of the parity database with both wave 5 seed layers and the three 5b files, serving the 5a and 5b mixes; the profile now covers waves 0 to 5.
- **Parity on the PGO binary:** every wave 5 route, seed 1: 516 requests, 292 MATCH, 224 INTENDED, 0 REGRESSION, the same as the release build.
- **Benchmarks:** 5a ×8.1 (release ×7.3), 5b ×4.9 (release ×4.3); against the release build ×1.15 and ×1.36 per route, with 22% and 26% less CPU per request ([performance](../performance/README.md#wave-5-results)).
