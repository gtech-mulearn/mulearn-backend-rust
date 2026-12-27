# Parity runs

Parity sends the same requests to Django and Rust, each on its own identical copy of the data, and classifies every difference ([ADR 0009](../adr/0009-ab-parity-harness.md)).

```sh
scripts/parity_run.sh [release|dist|pgo] [tools/parity.py args...]
# e.g. the full run on the PGO binary:
MULEARN_RS_BIN=$HOME/.cache/mulearn-rs/target-pgo-use/dist/mulearn-api scripts/parity_run.sh pgo
```

## What the script does

1. Builds two fresh copies of `mu_parity` (or of `PARITY_SOURCE`, e.g. `PARITY_SOURCE=mu_test_e2e` to compare on the dev clone's real rows): `mu_parity_dj` for Django and `mu_parity_rs` for Rust. Each copy gets `ANALYZE TABLE` on every table: right after a restore InnoDB can hold near-empty statistics, and one run had two Rust queries planned as cross products that hit the 10 s statement limit.
2. Empties the bench Redis cache (db 1), so Django serves nothing cached from an earlier run.
3. Starts Django `dev` on 127.0.0.1:8101 (gunicorn) and `mulearn-api` on 127.0.0.1:8201.
4. Runs `tools/parity.py`. The harness also serves a fake authserver and Discord webhook on 127.0.0.1:8199, which both servers use; the script gives both servers the fake's own `PROTECTED_API_KEY`, never the real one.
5. Stops both servers on exit.

## Options of `tools/parity.py`

| Option | Default | Meaning |
|---|---|---|
| `--seeds` | `1 2 3 4 5` | Request-set seeds |
| `--waves` | `0 1` | Waves whose requests are sent |
| `--reads-only` | off | Skip the writes |
| `--bodies` | off | Keep both answers of every REGRESSION in the report |
| `--django`, `--rust` | 8101, 8201 | Server URLs |
| `--dj-db`, `--rs-db` | `mu_parity_dj`, `mu_parity_rs` | Databases compared after writes |
| `--out` | `bench/results/parity.json` | Report (gitignored: it holds full bodies) |

## How the harness is built

`tools/parity.py` is the entry point. `tools/paritylib/core.py` holds what every wave shares: the database helper, HTTP calls, normalisation, the diff, the classification and the run loop (a request's `before` hook runs before each server's call, its `after` hook once it is classed). `tools/paritylib/upstream.py` is the fake authserver and webhook: the login proxies' answers and signup's token calls (a Google session is the JSON of its profile). Each wave is a package (`wave0`, `wave1`, `wave2`) with its fixtures, its requests and its rules.

- **Reads, then writes.** Every seed's reads of every wave come first; then each seed's writes, on rows no other seed touches.
- **Rows a write changes.** Wave 0 compares the rows a write leaves. Wave 1 compares what each write added and removed in its own copy (`ROWS = "delta"`). An earlier intended difference, such as a row Rust refused to save, therefore cannot make every later write look different.
- **Volatile values.** A write request may name regexes (`mask`) for values that differ by nature, such as a new row's id or its timestamps. A string difference matching one is dropped; any other difference is not.
- **One client address per request.** Rust throttles some public routes per client, so each wave-1 request sends its own `X-Forwarded-For` address. Rust trusts one proxy by default (`MULEARN_RS_TRUSTED_PROXIES`).
- **Shared cache.** Both servers use Django's Redis. A request may name a `before` hook, which runs before each server's call. The badge requests use it to drop the cached count, so each server counts for itself.
- **Rows made for the run.** The seeded copy has no notifications of its own users. Wave 2's `setup_writes` inserts the same notifications, broadcasts and receipts into both copies for three users per seed: a reader (30 rows over four days, two per second, every filter and paging form is read on them), a main user (every mark) and a side user (the two requests that leave an intended difference behind run last, on that user only). The main user also gets the Push Notifications capability and three team announcements with fixed ids, for the team tools. Each seed's setup first deletes dev's announcements whose creator seed.py removed: seed.py rewrites `user` with foreign key checks off, so 17 of them point at no user. Real data cannot hold such rows. Django's inner join on the creator hides them from its list while its count keeps them, so they would show up as false differences. Team requests that leave a difference behind run last. Django's delete-all removes every announcement and Rust's removes only the team's, so the next seed's setup first deletes from Rust's copy what Django's no longer has. For push, setup clears both users' devices, settings and campaigns, every campaign of an earlier seed, the push settings and Django's cached copy of them. It inserts two campaigns with fixed ids (one to cancel, one already sent; their `created_at` differ, because Django orders the list by that alone) and one delivery to mark opened. Each seed's tokens start with `pw2s{seed}:`, so the device check reads them by prefix, whoever holds them. Rust keeps a stats answer for a minute per `days`, so each seed asks for its own window and only the first seed asks for the default and the clamped one. Push requests that leave a difference behind (in devices, settings or the global settings) run after all other push requests.
- **Rules check Django's copy.** A wave-1 rule recomputes the intended answer from `mu_parity_dj` (for example the event visibility of ADR 0030, or a list's order with its tiebreak), so a corrupted Rust copy cannot explain itself.

## Reading the result

Every request carries a browser `Origin`, as the dashboard's do. Besides the status, the body, the rows a write leaves and the Discord messages, the harness compares these response headers: `access-control-allow-origin`, the preflight headers (allowed methods and headers as sets, max age) and the four security headers. It also sends three preflights (a login route, a public board, a path Rust does not serve) and one request with no `Origin` ([ADR 0019](../adr/0019-cors-and-security-headers-as-django.md)).

- **MATCH:** identical after normalisation (key order, role lists as sets, tie groups as sets, floats within 1e-9).
- **INTENDED:** explained by a catalogued fix (a latent-bug number) or an accepted difference. Each rule rechecks the data behind it, for example by recomputing a karma sum in SQL. A status code alone never makes a difference INTENDED.
- **REGRESSION:** anything else, and any header difference: no rule may explain one. Bisect, fix, and rerun, up to 5 iterations per wave.

Wave 0 result: 5 seeds, 1,345 requests, 1,146 MATCH, 199 INTENDED, 0 REGRESSION (release binary, 2026-12-17, with the request id, the browser headers and Wadhwani removed). Each seed sends the 4 browser cases and no longer the 2 Wadhwani boards. The first run with header checks found 15 regressions: Rust sent the security headers on preflights, Django does not. That was fixed before this run. Earlier runs: 1,335 requests with B23 and B25, and the PGO binary built before those two fixes, 1,325 requests, both 0 REGRESSION.

Wave 1 result: 5 seeds, waves 0 and 1 together, 2,580 requests, 1,988 MATCH, 592 INTENDED, 0 REGRESSION (release binary, 2026-12-19). Rerun after the shared-helper refactor (83bccd1) and the MySQL TLS fix: 2,580 requests, 1,992 MATCH, 588 INTENDED, 0 REGRESSION. Rerun after event visibility moved to `IN` lists: 2,580 requests, 1,990 MATCH, 590 INTENDED, 0 REGRESSION. Rerun after a per-IG lead's delete of a shared partner became an unlink (`cp:lead-unlink`, ADR 0032): 2,585 requests, 1,990 MATCH, 595 INTENDED, 0 REGRESSION. Drift check against Django at dev beb30fd0 (21 commits later; `DJANGO_DIR` pointing at a worktree), after profile levels stopped listing deleted tasks: 2,585 requests, 1,989 MATCH, 596 INTENDED, 0 REGRESSION. The one request that moved is rule B21: Django lists some rows without `ORDER BY`, so which requests differ only in order changes from run to run. Wave 1 alone sent 1,235 requests: 850 MATCH and 385 INTENDED. Wave 0 in the same run sent 1,345: 1,138 MATCH and 207 INTENDED. The rules used most were W1-B33 (event visibility, 118 requests), W1-B8 (session calendars, 47), W1-B9 and W1-B16 (30 each).

Wave 2 result (the notification feed, the team announcement tools and push): 5 seeds, waves 0 to 2 together, 3,622 requests, 2,749 MATCH, 873 INTENDED, 0 REGRESSION (release binary, 2026-12-20). Wave 2 alone sent 1,037 requests: 757 MATCH and 280 INTENDED. The team tools' share was 160 requests (120 MATCH, 40 INTENDED), and push sent 467 (417 MATCH, 50 INTENDED). Wave 1 sent 1,240 (851 and 389) and wave 0 1,345 (1,141 and 204). The wave-2 rules used were W2-NTF-5 (the feed's tie order, 115 requests), W2-NTF-1 (ids that are not uuids, 35), W2-NTF-2 (the badge counts broadcasts, 15), `to-day` (a bare `toDate` covers its whole day, W2-NTF-28, 15), W2-NTF-21 (legacy hyphenated ids, 10), W2-NTF-9 (the 100-id cap, 5) and `bad-date` (an impossible date is ignored, W2-NTF-29, 5). The team tools added W2-NTF-25 (only team announcements can be edited or deleted, and delete-all removes only those, 10), W2-NTF-3 (a send link longer than the column is a field error, not a 500, 5), W2-NTF-19 (a repeat send within 60 seconds is refused, 5), W2-NTF-24 (a link that is neither https nor an app path is refused, 5) and W2-NTF-31 (`to=9999-12-31` is no upper bound, not a 500, 5). Push added W2-NTF-10 (a value of the wrong JSON type is a 400 with the field's message, not a 500, 20), W2-NTF-11 (only JSON booleans are booleans and only numbers are hours, 15), W2-NTF-22 (only FCM-shaped tokens register, and an account keeps 10 active devices, 10) and W2-NTF-12 (a `types` key that cannot push is refused, 5). Campaign `send` and `admin/test/` were still on Django then (ported in wave 4d) and were not compared. The first wave-2 run stopped in the harness: the seeded copy has no notifications of its own users, so the reads now run on rows the run inserts.

Parity found two bugs in the port. Both were fixed before the run above:

- The global count counted suspended users. Django leaves them out.
- A user the external lookup cannot find got a body `statusCode` of 404. Django answers HTTP 404 with 400 in the body ([envelope](../modules/platform/envelope-and-errors.md)).

It also found five gaps in the harness, where Rust was right and a rule was missing or wrong:

- The wave-0 karma feed oracle left out suspended users. Django's feed counts them for their college ([feed](../modules/profile/feed.md)).
- Django lists a profile's `role_verification` with no `ORDER BY`. It is now compared as a multiset.
- No rule covered a logged-in viewer opening an event of their own scope ([ADR 0030](../adr/0030-one-event-visibility-rule.md)).
- The featured-events rule checked the page length without `perPage`.
- No rule covered a campus whose Campus Lead link is revoked (W1-B45).

`scripts/serve_rust.sh` refuses a release or dist binary older than the sources, so a run cannot test stale code by mistake.

### Re-judging a saved run

`tools/parity_replay.py --in RUN.json --waves N` gives the REGRESSIONs of a run saved with `--bodies` to the current rules, without starting a server. Rules that read the copies see them as the last wave left them, so a replay is a quick check while a rule is written and the live run is what counts. `--out NEW.json` writes the run with the replayed verdicts, each changed one marked `"replayed": true`. Publish such a file only when every rule that changed a verdict reads no database: the end-to-end report's wave 2 used it for W2-NTF-42, whose rule compares the two answers alone. The saved run does not keep each request's caller, so requests that share a name, method and path (wave 0's `own:edit`, one per actor) are all matched to the last one built; a rule that reads the caller's rows can only be confirmed by a live run there.

## Checking the harness itself

```sh
# Django against itself: must be all MATCH
scripts/parity_run.sh release --seeds 1 --reads-only --rust http://127.0.0.1:8101 --rs-db mu_parity_dj
# A corrupted Rust copy: must report REGRESSIONs
PARITY_MUTATE_SQL="UPDATE wallet SET karma = karma + 1" scripts/parity_run.sh release --seeds 1 --reads-only
```

Wave 1 passed both checks on 2026-12-19. Django against itself: 217 of 217 reads MATCH. A Rust copy with seven corruptions gave 64 REGRESSIONs, with every corrupted area flagged. The corruptions were: an IG renamed, 40 scheduled sessions turned into requests, campus social link dates moved, 3 jobs expired, 10 campus events made global, hiring dates moved and a state renamed.

## Two Rust builds against each other

<a id="build-against-build"></a>

A change that must alter no answer, such as the roles-as-data plan's step 2 (permissions split by action, with the same holders), is checked build against build. `PARITY_BASELINE_BIN` names an older `mulearn-api`, which then serves the Django side (8101, `mu_parity_dj`) in place of Django:

```sh
# the baseline, built from an export of the old commit (not a worktree), in its own target directory
git archive 95a0edb | tar -x -C /mnt/storage/mulearn-rs/baseline-95a0edb
(cd /mnt/storage/mulearn-rs/baseline-95a0edb && CARGO_TARGET_DIR=/mnt/storage/mulearn-rs/target-baseline cargo build --release -p server --bin mulearn-api)
PARITY_BASELINE_BIN=/mnt/storage/mulearn-rs/target-baseline/release/mulearn-api \
    scripts/parity_run.sh release --seeds 1 2 --waves 0 1 2 3 4 5
```

The baseline gets its own Redis cache and broker dbs (11 and 12 of the bench Redis, emptied first): two Rust servers on one db would share throttle counters, role cache versions and one-time tokens. Every verdict but MATCH needs a look, because an INTENDED rule explains a difference from Django, not a change between two Rust builds. When a difference shows, running the new binary on both sides (`PARITY_BASELINE_BIN` set to it) tells harness noise from a real change.

The harness was built for Django against Rust, so a build-against-build run shows differences that are not changes. Read these as noise:
- **Ids of rows the run makes.** Both builds give new rows random UUIDs, so ids differ, and so does every list sorted by id (the roles list, the organisation verify list) once the run has added rows to it.
- **Calls to the fakes.** The fakes tell the sides apart by the caller, and both callers are now `mulearn-api`, so every call either build makes is filed under the Rust side. Such a request shows each call twice on the Rust side and none on the other (KKEM, QSeverse, the media store). The media store then refuses the second upload of the same key with 409, and the baseline answers 500.
- **Queued jobs.** The baseline queues on broker db 12, which the harness does not read, so rows of queued jobs and counts read from the queue show on one side only.
- **Ties and write times**: microseconds of `updated_at`, and the order of equal sort keys.

What would show a real change is a different status or refusal, or a difference in a list the run did not write to. The step 2 run (2026-12-27, 95a0edb against the new build, seeds 1 and 2, every wave) had 9996 MATCH, 77 INTENDED and 121 differences. Each difference was one of the kinds above, and no route changed its status or its refusal.
