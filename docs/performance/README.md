# Performance: Django vs Rust

Open [django-vs-rust.html](django-vs-rust.html) in a browser. It is one self-contained file with no network access, and it follows the system's light or dark mode. It has:

- the headline numbers;
- the fixed workload, build by build, and each of its 11 request mixes;
- every wave 0 operation, with throughput, median latency, 99th percentile and CPU per request;
- rollups per module and per service;
- ten function-level cases;
- peak memory;
- how everything was measured.

Every chart has a table view below it.

## Wave 0 in numbers

| Measure | Django `dev` | Rust | Gain |
|---|---|---|---|
| Fixed workload, wall time | 567.3 s | 4.02 s (fat LTO + PGO) | 141× |
| Fixed workload, peak memory | 2,361 MB (12 workers) | 47.8 MB (one process) | 49× less |
| Throughput per operation | | | geometric mean ×30.7 over 36 operations |
| Slowest gain | authserver proxies, change-password | | about ×2 |
| Largest gain | paged and searched student boards | | over ×10,000 |
| CPU per request | | | median ×55 less |

The machine was an AMD Ryzen 5 5500U (6 cores, 12 threads) with MySQL 8.4 in a local container. Both servers used the same database copy, the same Redis and the same local fakes for the authserver and the Discord webhook.

## Reading the per-operation results

- **Throughput counts every answer, errors included.** Django answered some requests with 500 under load:
  - `PATCH ig-edit/`: 62 %. Parallel saves deadlock; this is B24, fixed in Rust by [ADR 0017](../adr/0017-lock-user-row-in-profile-writes.md).
  - `POST cover-pic/`: 12 %.
  - The public `user-profile/{muid}/`: 3.4 %.

  The page marks these rows with ⚠.
- **The proxies and change-password measure something else.** The four proxies wait on the same local fake authserver on both sides, so their gain of about ×2 mostly measures that fake. Change-password is bound by 600,000 PBKDF2 iterations on both sides.
- **Board and rank answers come from a snapshot.** Rust serves boards and ranks from an in-memory snapshot rebuilt every 60 s ([ADR 0006](../adr/0006-in-memory-ranked-snapshot.md), [ADR 0016](../adr/0016-sixty-second-freshness.md)). Django ranks with SQL on every paged or searched request. This is where the largest gains come from.

## Reading the function results

Six of the ten cases compare the same work. Four do not, and the page marks them `≠`:

- **`search_fold`:** Rust also strips accents. Python only casefolds.
- **`board_build`:** Rust also builds the columns and the folded search buffer. This runs once a minute in the background, and it is what makes `board_search` ×297 faster.
- **`board_page`:** Rust builds the 20 response rows. The Django case only slices its cached list.
- **`profile_rank`:** this one differs by design. Django runs SQL counts, Rust does a snapshot lookup.

In three of them Rust takes longer per call than the Django function:

- `search_fold` runs once per snapshot build and once per search term.
- `board_build` runs in the background.
- `board_page` takes 14 µs per request.

None of the three is on a slow path.

## Peak memory in the long run

The per-operation run also exercises every cache and every write. Its process peaks were 2,279 MB for Django's workers and 393 MB for Rust. The Rust peak grew during the run. Caches filling up and the allocator keeping freed memory are the likely causes. This has not been profiled yet.

## Wave 1 baseline (Django only)

Measured on 2026-12-17, before any wave 1 code exists, so the wave has a fixed point to compare against. The workload is 20 public GETs that work on unseeded data (`bench/scenarios/wave1_get.json`), on a copy of the bench database (`mu_parity_w1`, 50k users), at concurrency 16. Every request answered 200. Results: `bench/results/wave1_baseline.json`.

| Group | Scenarios | Requests | Wall time | Django CPU per request |
|---|---|---|---|---|
| Cached (app version, counts, IG list, location lists, top 100) | 7 | 14,000 | 10.8 s | 5.6 ms |
| Uncached, cheap (levels, public lists, profile picture) | 7 | 7,000 | 7.2 s | 7.3 ms |
| Heavy (IG detail, IG top 100, session calendars) | 6 | 960 | 40.8 s | 245 ms |
| **Total** | 20 | 21,960 | **58.8 s** | |

Django's workers used 1,344 MB idle and peaked at 2,458 MB.

The heavy group is 4 % of the requests and 69 % of the time:

| Scenario | req/s | p50 | p99 | Django CPU per request |
|---|---|---|---|---|
| Public IG detail | 9.6 | 1,675 ms | 2,850 ms | 760 ms |
| IG top 100 (two IGs) | 15.6 | 981 ms | 1,230 ms | 7.9 ms |
| Company session calendar | 37.2 | 385 ms | 1,057 ms | 213 ms |
| Company session calendar, one month | 39.1 | 351 ms | 1,093 ms | 214 ms |
| IG mentor session calendar | 63.7 | 128 ms | 851 ms | 126 ms |
| Campus mentor session calendar, one month | 56.9 | 265 ms | 626 ms | 151 ms |

IG detail and the calendars spend much of their time in Python: hundreds of milliseconds of Django CPU per request. IG top 100 spends its time in MySQL: 8 ms of Django CPU, about a second of latency. Rust has to fix them in different ways: the first by doing less work per row, the second with a better query or a snapshot.

Left out: `external/user` and `campus-details` (per-IP throttles of 100 and 60 a minute), and the event, job, career-lab, college and community-partner routes, which need seeded data first.

## Wave 1 results

Measured on 2026-12-19 with `scripts/bench_wave1.sh`. Each run times Django dev and then Rust, each on a fresh copy of the 50k-user bench database (`mu_parity_w1`), at concurrency 16. Every request answered 2xx except Django's TOP100 board, which answers 500 under this load (marked on the page). Results: `bench/results/wave1_*.json`; the page is [django-vs-rust.html](django-vs-rust.html).

| Mix | Build | Django | Rust | Gain | Peak memory, Django → Rust |
|---|---|---|---|---|---|
| 20 unseeded GETs (`wave1_get.json`) | release | 58.3 s | 3.21 s | ×18 | 2,551 → 94 MB |
| same | fat LTO | 60.0 s | 3.14 s | ×19 | 2,538 → 92 MB |
| same | fat LTO + PGO | 60.5 s | 3.32 s | ×18 | 2,528 → 92 MB |
| 20 GETs on the wave 1 data layer (`wave1_seeded.json`) | fat LTO + PGO | 101.0 s | 20.6 s | ×4.9 | 2,389 → 110 MB |

Geometric mean of the per-mix throughput gain over all 40 mixes: ×24.8. Django's wall time moves by up to 30 % between runs on this machine, so the three builds are within noise of each other on the unseeded mix: every request there is 1–3 ms of Rust time.

Where the time goes:
- **The largest gains** are the routes Django computed in Python per request: the session calendars (×200–370), IG top 100 (×1,389, now an index read), the event calendars (×180–950, cached 60 s per ADR 0025) and the levels page (×104).
- **The smallest gains** are the routes whose time is MySQL's: the logged-in events list (×1.06), the college list (×2.0), the anonymous events list and search (×2.0–2.2) and one college (×3.0). Their COUNT and page queries do an index merge over about 7,000 index entries each, and at 16 clients MySQL's CPU is the limit for both servers. The owner chose the index: `db-scripts` alter 1.97 (branch `rust-migration`, not yet deployed) replaces `idx_events_deleted_at` and `idx_events_scope` with `idx_events_active (deleted_at, status, end_datetime, scope, scope_org_id, scope_ig_id)` and `idx_events_scope_active (scope, deleted_at, status, end_datetime)`. On the bench copy it takes the public list from 258 to 992 requests a second on Rust (Django 124 to 194), the logged-in list from 140 to 470 (Django 138 to 217) and the dashboard calendar from 208 to 453, and the count queries from 8–12 ms to 0.4–1.3 ms. The figures in the table above are without it, as the schema is today. The college list got the same look. Its figures (members, alumni, karma) fetched every matching table row after the index lookup: about 800 membership rows and 5,000 karma rows per page of 10 colleges. `db-scripts` alter 1.98 (same branch, not deployed) widens `idx_karma_activity_log_user_created` to `idx_karma_activity_log_user_karma (user_id, created_at, appraiser_approved, karma)` and `idx_user_organization_link_org_verified` to `idx_user_organization_link_org_members (org_id, verified, user_id, created_at, is_alumni)`, so those figures come from the indexes alone. Both start with the old columns, so every query the old indexes served can still use them. In a run of just these routes on the bench copy, the college list goes from 90 to 323 requests a second on Rust (Django 16.5 to 120.6) and one college from 912 to 1,668 (Django 263 to 311); per page the karma query drops from 884 ms to 12 ms and the members query from 89 ms to 1.7 ms. The IG detail page, which also reads karma by user, did not change.
- **Fixed while measuring:** the logged-in events list was first slower than Django (×0.56): the visibility rule ran two correlated subqueries per event row. It now reads the viewer's organisations and IGs once and uses `IN` lists, as Django does. The same change took the dashboard calendar from 106 to 214 requests a second (Django 66).

## Wave 2 results

Measured on 2026-12-24 with `scripts/bench_wave1.sh` and `bench/scenarios/wave2_get.json`: 23 GET routes of the learner core (13 cheap ones ×1,000 requests, 10 admin lists and pages ×160), on a fresh copy of mu_bench at concurrency 16. Writes, the CSV exports and the routes that mail or call out are left out. Every request answered 2xx on both servers. Results: `bench/results/wave2_*.json`.

| Build | Django | Rust | Geometric mean gain | Memory, Django → Rust (idle / peak) |
|---|---|---|---|---|
| release | 81.4 s | 34.8 s | ×6.6 | 1,326 / 2,357 → 85 / 156 MB |
| PGO + fat LTO | 84.6 s | 35.0 s | ×7.6 | 1,327 / 2,335 → 65 / 135 MB |

The PGO build (`scripts/pgo_build.sh`, trained on the wave 0, 1 and 2 mixes) serves the same routes 6.6 % faster than the release build on the geometric mean (9.6 % on the 13 cheap routes) and uses 20 MB less memory. Its total time is unchanged, because the heavy routes wait on MySQL; Django's own run was 3 s slower this time, which is why its gain reads ×7.6 rather than ×7.0.

Where the time goes:
- **The largest gains** are the reference lists of signup (×18–80, served from memory), the badge and the caller's own pages (×7–15) and the admin user list (×11).
- **The smallest gains** are the routes whose time is MySQL's at 16 clients: the admin IG list (×1.5, 0.9 s a request on Rust), the IG and task admin pages (×1.4–1.5), the admin user search (×1.4) and the role queue (×1.07). Their counts and searches read most of the 50,000 accounts or 101,000 IG links per request on both servers.
- **One route is slower:** the organisation verification queue (×0.59, 74 ms against 42 ms at the median). Rust leaves out suspended accounts, which Django lists, so its count looks up the account of each of the 4,328 pending links (about 14 ms of MySQL); Django's count reads the link table alone (8 ms).
- **Fixed while measuring:** the first run had the admin user list level with Django, its search and the organisation queue slower. MySQL answered "not suspended" through the `suspended_by` index (a NULL for nearly every account) and so fetched every active row one by one: 102 ms for the count of active users. Written as one `COALESCE` the same test is a 15 ms scan ([database and state](../modules/platform/database-and-state.md)), and the admin list went to ×11. The searched user count also dropped a wallet join it never read (×0.8 → ×1.4).

## Wave 3 results

Measured on 2026-12-25 with `scripts/bench_wave1.sh` and `bench/scenarios/wave3_get.json`: 25 GET routes of organisations, campus and roles (12 cheap ones ×1,000 requests, 13 dashboards and lists ×160), on a fresh copy of mu_bench with the wave 3 layer (`bench/scenarios/wave3_layer.sql`: the busiest Campus Lead also holds the Zonal and District Campus Lead roles, and one Enabler gets five colleges), at concurrency 16. Writes, the CSV exports and the routes that mail or call out are left out. Every request answered 2xx on both servers. Results: `bench/results/wave3_*.json`.

| Build | Django | Rust | Geometric mean gain | Memory, Django → Rust (idle / peak) |
|---|---|---|---|---|
| release | 218.4 s | 38.8 s | ×5.6 | 1,327 / 1,845 → 117 / 158 MB |
| PGO + fat LTO | 214.8 s | 38.1 s | ×5.7 | 1,329 / 1,846 → 108 / 158 MB |

The PGO build (`scripts/pgo_build.sh`, now trained on the wave 0 to 3 mixes, the wave 3 layer included) serves the same routes 5.4 % faster than the release build on the geometric mean (8.3 % on the 12 cheap routes) and idles 8 MB lower. Its total time is 0.7 s shorter; the heavy routes wait on MySQL.

Where the time goes:
- **The largest gains** are the campus level chart (×320: Django's count joins every level link of the platform to its users' organisation links and filters inside the count, 2.2 s a request; Rust counts the college's members per level, 7 ms), the zonal and district details (×84 and ×30, see below), the college and affiliation lists (×15–16), the enabler's campuses and the learner home (×11–12).
- **The smallest gains** are the routes whose time is MySQL's on both servers: the role list (×1.1; it counts each role's links on both servers, 42,634 of them for Student), the zonal student list (×1.2, about 1 s a request on both: each of the zone's 6,355 members is ranked against the others), the public enabler list (×1.4; 1,365 Enabler links, each checked for a public profile) and the district student list (×1.5). Going further needs a schema change (a kept count, an index), left to the owner.
- **Fixed while measuring:** the first run (ace49c1) had the zonal details slower than Django (×0.62) and the district details level (×0.98). Each request summed the region's members, wallets and month of karma logs in one aggregate: 146 ms of MySQL for a zone of 6,355 members, where Django counted log rows in a month window that is empty every December (W3-ZD-1). The figures are now kept 60 seconds per region, as the region ranking already was (`RANKS_TTL`), and built once for callers who arrive together: ×84 and ×30.

## Wave 4 results

Measured on 2026-12-26 with `scripts/bench_wave1.sh` and three GET workloads on fresh copies of the parity database (`mu_bench` has no events, circles, interns or career lab rows): `bench/scenarios/wave4a_get.json` (27 routes of events, circles, projects and the catalogue), `wave4b_get.json` (32 of companies, mentors and the career lab) and `wave4cd_get.json` (19 of interns, media content, profile and the 4d leftovers). Cheap routes run ×1,000 and lists, exports and dashboards ×160, at concurrency 16. Writes and the routes that mail or call out are left out. Every request answered the same status on both servers except `share-user-profile/` (500 on Django, 200 on Rust, [ADR 0013](../adr/0013-keep-share-rank-permute-qrcode-routes.md)), which the geometric mean leaves out. Results: `bench/results/wave4*_*.json`.

| Build | Django | Rust | Geometric mean gain (77 routes) | Memory, Django → Rust (idle / peak) |
|---|---|---|---|---|
| release | 126.6 s | 13.9 s | ×10.4 (4a ×9.0, 4b ×14.3, 4c and 4d ×7.1) | 1,332 / 2,016 → 55 / 90 MB |
| PGO (trained on waves 0 to 4) | 125.2 s | 12.6 s | ×11.5 (4a ×10.5, 4b ×15.6, 4c and 4d ×7.9) | 1,329 / 2,016 → 38 / 68 MB |

The PGO build (`scripts/pgo_build.sh`, now with a second training run on the wave 4 mixes) takes 10% less time than the release build in total, ×1.12 per route as a geometric mean, and 26% less CPU per request (46 against 62 ms summed over the routes). Four routes lost 2 to 8% against the release build: the media office-hours and salt-mango-tree lists, the project detail and the mentor activity page.

Where the time goes:
- **The largest gains** are the public company job list (×102) and company page (×62): Rust keeps both 60 seconds per company ([ADR 0016](../adr/0016-sixty-second-freshness.md)), where Django ran 5 to 17 queries a request and 4 more per job. Then come the skill dropdown (×54), the career lab hiring CSV (×50), the all-jobs list (×29) and the project, category and channel lists (×16–24).
- **The smallest gains** are the IG and task CSV exports (×2.6 and ×2.8): each request counts every interest group's members, or reads every task with its links, in MySQL, on both servers. Next come the mentor activity and roster pages (×4.8 and ×6.5) and the circle members (×4.3), which also wait on MySQL.
- **Fixed while measuring:** the first run (22e9ae3) had the intern CSV export slower than Django (×0.7: 43 ms against the paged list's 2.5 ms on the same query). axum 0.8 leaves Nagle's algorithm on, so a streamed answer waited for the client's delayed acknowledgement (40 ms on Linux) before its last piece. Every connection is now served with `TCP_NODELAY` (efcaf8b): the export is ×5.6, and every streamed CSV of every wave gains the same 40 ms.

## Wave 5 results

Measured on 2026-12-26 with `scripts/bench_wave1.sh` and `bench/scenarios/wave5a_get.json` on a fresh copy of the parity database with the seed layer `bench/scenarios/wave5a_layer.sql`:
- 600 vouchers;
- 200 short links with 20,000 clicks, 5,000 of them on one link;
- 18 capability types granted to roles and users.

Nine cheap routes run ×1,000 and five heavy ones (exports, analytics, the voucher template) ×160, at concurrency 16, as an Admin. Writes, the error log and the routes that mail or call Razorpay are left out. Every request answered the same status on both servers. Results: `bench/results/wave5a_release.json`.

| Build | Django | Rust | Geometric mean gain (14 routes) | Memory, Django → Rust (idle / peak) |
|---|---|---|---|---|
| release (sub-wave 5a) | 114.6 s | 7.2 s | ×7.3 | 1,328 / 2,164 → 67 / 169 MB |
| PGO (trained on waves 0 to 5) | 103.3 s | 6.8 s | ×8.1 | 1,327 / 2,182 → 44 / 151 MB |

The PGO build (`scripts/pgo_build.sh`, now with a third training run on the wave 5 layers) takes 6% less time than the release build in total, ×1.15 per route as a geometric mean, and 22% less CPU per request (39 against 50 ms summed over the routes). Django's own run was 11 s faster this time. The voucher list and search lost 9 to 13% of their time against the release build while their CPU fell by a third: both wait on MySQL.

Where the time goes:
- **The largest gains:**
  - the voucher CSV export, ×215: Django ran four queries per voucher;
  - the capability type list, ×33;
  - the dynamic user list and the voucher template, ×12.
- **The smallest gains** are the discord moderator's pending counts (×1.7), its leaderboard (×2.1) and its task list (×3.6), and the voucher list and search (×3.2 and ×3.3). Both servers wait on MySQL for each of these; Rust spends under 1 ms of CPU a request.
- **Fixed while measuring:** the first run (759321b) had the link analytics slower than Django (×0.85). Its eight `GROUP BY`s took 237 ms, because nearly every click has its own IP address, while reading the rows took 31 ms. Rust now reads the link's clicks once and counts them in memory (09ad08a): ×3.1, 146 ms against Django's 455 ms at the median. The peak memory of 169 MB comes from this route: 16 concurrent requests, each holding a link's 5,000 clicks.

### Sub-wave 5b

Measured on 2026-12-26 with `bench/scenarios/wave5b_get.json` on a fresh copy of the parity database with the seed layer `bench/scenarios/wave5b_layer.sql`:
- the KKEM integration row with test values;
- 1,000 verified KKEM members;
- an R2 cover for every user (6,002 media rows).

Eleven GETs, at concurrency 16:
- **KKEM partner reads,** with a test partner key: the member list ×100, and the list since a date ×160;
- **media:** the worker's `resolve/`, a 64 KiB picture, a 1 MiB PDF, a `304`;
- **profile:** the cover picture and a profile read.

The routes that call KKEM or QSeverse, and every write, are left out. Every request answered the same status on both servers. Results: `bench/results/wave5b_release.json`.

| Build | Django | Rust | Geometric mean gain (11 routes) | Memory, Django → Rust (idle / peak) |
|---|---|---|---|---|
| release (sub-wave 5b) | 30.3 s | 7.0 s | ×4.3 | 1,327 / 2,119 → 57 / 91 MB |
| PGO (trained on waves 0 to 5) | 26.4 s | 5.4 s | ×4.9 | 1,327 / 2,105 → 41 / 75 MB |

The PGO build takes 23% less time than the release build in total, ×1.36 per route, and 26% less CPU per request (22 against 30 ms summed over the routes). Every route gained, from ×1.16 (the KKEM link status) to ×1.66 (the cover picture). The 1 MiB PDF stays slower than Django (×0.65): gunicorn's `sendfile`, below.

Where the time goes:
- **The largest gains:**
  - the worker's `resolve/`, ×9.6;
  - the KKEM hackathon stats, ×8.6;
  - a `304`, ×7.0;
  - the profile read, ×6.3.
- **The KKEM member list** (1,000 members) is ×3.2: Django spends 610 ms of CPU a request, Rust 17 ms. The list since a date (×1.8) waits on MySQL on both servers.
- **The 1 MiB PDF is slower on Rust: ×0.58,** 8.5 ms against 4.9 ms at the median, with the same CPU a request (2.8 ms) on both servers.
  - **Why:** gunicorn hands Django's file to the kernel with `sendfile`, which a safe hyper body cannot do.
  - **Tried:**
    - 1 MiB reads were slower still: 10.4 ms, 4.3 ms of CPU, 107 MB peak;
    - reading files up to 2 MiB whole saved 2 ms but held each file in memory for the whole download.
  - **Kept:** files up to 256 KiB, such as covers and pictures, are read whole in one trip; larger files stream 64 KiB at a time, never past the `Content-Length` they announced.
  - **In production,** the web server in front should serve large media itself.

## Rebuilding the page

```sh
scripts/bench_ops.sh $HOME/.cache/mulearn-rs/target-pgo-use/dist/mulearn-api --duration 8 --label wave0  # per operation
~/.cache/mulearn-rs/django-dev-venv/bin/python tools/microbench.py run --data ~/.cache/mulearn-rs/microbench_data.json \
    --db mu_parity_perf --out "$PWD/bench/results/micro_py.json"                                       # Django functions
cargo run --release -p server --example microbench -- ~/.cache/mulearn-rs/microbench_data.json \
    > bench/results/micro_rs.json                                                                     # Rust functions
python3 tools/perf_report.py                                                                          # writes django-vs-rust.html
```

The workload stages come from `bench/results/bench_*_warm.json` ([benchmarks.md](../operations/benchmarks.md)). Never compile while a benchmark runs.

The per-operation run used the PGO binary built before B23 and B25. Neither fix touches a measured hot path: one is an extra condition in the ig-edit role lookup, the other changes how the password is read and adds a length check. The function run used the current code, including the ASCII fast path in `search::fold`.
