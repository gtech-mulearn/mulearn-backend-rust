# End-to-end runs: the dashboard on mulearn-rs, parity on real data, load tests

Three runs check the Rust backend the way people will use it, all on local machines and local databases:

1. **The stack and the browser.** The dashboard (branch `rust-migration`) runs against mulearn-rs and the authserver (branch `rust-migration`). Playwright logs in as every persona and opens every page. Targeted flows write data through the UI.
2. **Parity on real data.** Every wave's requests are sent to Django and to Rust, on copies of the dev clone with the seeded world merged in.
3. **Load.** Rust alone, on the same data. It measures every read operation, then runs a concurrency ramp, a soak and a spike.

Nothing reaches a real outside service:
- outbound HTTP goes to a dead proxy;
- mail goes to a local sink;
- push has no credentials;
- every key is made for the run.

## The database

`scripts/local_db.sh e2e mu_test_e2e 1 3000` builds `mu_test_e2e`: every row of the dev clone, with the seeded world merged on top. See [local-databases.md](local-databases.md) for how the merge treats a seeded row that matches a dev row.

Each run works on its own copy and never on `mu_test_e2e` itself:

| Run | Copy |
|---|---|
| Browser runs | `mu_test_e2e_ui`, re-made by `e2e_stack.sh start` (`E2E_KEEP_DB=1` keeps it) |
| Parity | `mu_parity_dj` and `mu_parity_rs` (`PARITY_SOURCE=mu_test_e2e`) |
| Load | `mu_parity_load` |

## 1. The stack

```sh
scripts/e2e_stack.sh start API_BIN WORKER_BIN    # e.g. the snapshot binaries in /mnt/storage/mulearn-rs/snap/
scripts/e2e_stack.sh status
scripts/e2e_stack.sh stop                        # stops only what start started (its recorded pids)
```

| Port | Process |
|---|---|
| 8080 | The gateway (`tools/e2e_gateway.py`), the dashboard's API base. It sends the authserver's own routes (`request-otp`, `get-access-token`, `logout`, `token-verification`, Google and Apple) to the authserver, as nginx does, and everything else to mulearn-api. |
| 8200 | mulearn-api |
| 8001 | The authserver, from the `authserver` checkout's `rust-migration` branch (Python 3.12 venv in `E2E_AUTH_VENV`) |
| 9211 | mulearn-worker's health endpoint. The worker sends mail to the sink. |
| 2525 | The SMTP sink (`tools/e2e_smtp.py`). Each mail is kept as `E2E_RUN/mails/<n>.eml`, with the envelope recipient in `X-Envelope-To`. |
| 6391 | Redis, container `mulearn-e2e-redis`. Port 6379 belongs to another project. |

The run makes its own `SECRET_KEY`, `PROTECTED_API_KEY` and `BACKEND_API_KEY` (`E2E_RUN/keys.env`, mode 0600). mulearn-api and the authserver share them, so tokens the authserver signs pass Rust's check. From the backend's `.env` the script reads only the local database login, for the authserver, and never prints it.

### The dashboard

Run it from the `mulearn-dashboard` checkout on the `rust-migration` branch, on port 3100. Port 3000 may be in use by something else.

```sh
NEXT_PUBLIC_DJANGO_API_URL=http://127.0.0.1:8080 NEXT_PUBLIC_ALLOW_LOCAL_API=true bun run build
bun run start -p 3100
```

See the dashboard's `docs/rust-migration/README.md` for its settings.

### Personas and pages

```sh
python3 tools/e2e_personas.py --db mu_test_e2e_ui    # one account per persona, a password for this run
python3 tools/e2e_pages.py    --db mu_test_e2e_ui    # every dashboard route, dynamic segments filled
```

How personas are chosen:
- `e2e_personas.py` picks, for each role the dashboard treats differently, an active account whose link to that role is verified, active and not revoked, without Admins and with as few other roles as possible.
- The four campus personas (Campus Lead, Lead Enabler, Enabler, Campus IG Lead) must also be verified members of a college, since their pages read their campus.
- A seeded account is preferred over a dev-clone account.
- A role nobody holds cleanly (Zonal and District Campus Lead, Fellow, Tech Team, Comic Admin, Appraiser) is given, on the copy, to a seeded student of a college in a district.
- Each chosen account gets a random password, stored as a Django hash on the copy.

The output, `e2e/.auth/personas.json`, is gitignored and mode 0600.

The admin persona is the dev clone's own admin, `admin@mulearn`. Its password is read from `E2E_ADMIN_PASSWORD` when the tests run. It is never written to a file and never changed.

### Browser tests

```sh
cd e2e && bun install                 # @playwright/test, pinned to the cached Chromium build
E2E_ADMIN_PASSWORD=... npx playwright test
```

`global-setup.ts` logs every persona in through the dashboard's login form and saves each browser state. The login call reaches mulearn-api, which forwards it to the authserver. Results go to `e2e/out/logins.json`.

`tests/crawl.spec.ts` opens every page as every persona, and logged out. For each page it records:
- whether the page rendered, turned the persona away, or broke;
- every API call: method, path, status, time, which upstream served it, and request id;
- console and page errors;
- a screenshot.

The results go to one file per persona in `e2e/out/crawl/`. A page whose API calls answered 5xx fails the test.

A signed-in persona can be logged out by the crawl itself: a full page load cancels a token refresh still in flight, and the authserver has already used up the refresh token. So before each page load the crawl waits for refreshes in flight (`settle` in `lib/record.ts`). If a signed-in persona still lands on `/login`, it logs in again and retries the page once, and records `session-lost` if that fails too. Set `E2E_SKIP_LOGIN=1` to reuse the saved logins, and `E2E_ONLY=admin,learner` to crawl a few personas.

### Write flows

`tests/flows/*.spec.ts` drive a task through the dashboard from start to finish, as the personas who do it: signing up with the mailed code, editing a profile, joining a group, a learning circle, a company job and its application, admin create-edit-delete of tasks, colleges, short links and users, an intern's timesheet and leave, a role request's approval, an announcement, and the session (refresh, a forged token, logout). Each step records its API calls and time; `lib/flows.ts` reads `mu_test_e2e_ui` to check the rows each step should leave, and the SMTP sink for mailed codes. Results go to `e2e/out/flows/<flow>.json`, with screenshots beside them.

```sh
cd e2e && E2E_ADMIN_PASSWORD=... npx playwright test tests/flows --workers 1 --reporter=line --trace off --output /tmp/flows-out
```

- Use `--reporter=line` and your own `--output`: the configured json reporter writes `out/playwright.json`, which the crawl also writes, and Playwright empties its output folder at each start.
- With the default trace setting, runs have hung after the test finished.
- The flows change the data: run them after the crawl, or on a fresh copy (the stack makes one at each start). The interns flow can run once per IST day (a second timesheet that day is refused with 409), and the learning-circle flow needs the learner's college still verified, so run it before the profile flow, which moves the learner to another college pending approval. The profile flow moves the learner to the campus lead's campus (the lead's newest verified College, as mulearn-api reads it), choosing its State and District in Edit Profile when it lies in another district, and the campus-approval flow verifies that move. A second run on the same copy finds the learner already in that campus and reports the approval as not testable; restart the stack for a fresh copy.

### The per-operation sweep

```sh
E2E_ADMIN_PASSWORD=... scripts/e2e_sweep.sh API_BIN census.json sweep.json
```

The browser reaches only the operations the dashboard calls. The sweep (`tools/e2e_sweep.py`) sends every operation of the Django census (`tools/census.py`) once logged out and once as each persona (`E2E_SWEEP_AS=all`, the default, with the admin last; or keys such as `learner,admin`).
- A path parameter takes a real id where a list read earlier holds one under the same path prefix, and a dummy otherwise. A read that needs a query parameter gets a plausible one. Writes send `{}`.
- The passes run in this order: reads, creates and edits, deletes, then deleting one's own account.
- Each answer is recorded with its status, time and envelope message, with emails and muids masked.

The sweep deletes real rows, so it never runs on the browser runs' database. The script:
- copies the stack's database to `mu_test_e2e_sweep`;
- starts a second mulearn-api on 127.0.0.1:8202 with a media folder of its own, Redis databases 5 and 6 (no worker reads them), a dead authserver and rate limits raised;
- runs the sweep, then stops that API and drops the copy.

Logins go through the stack's gateway, so the stack must be running.

## 2. Parity on real data

```sh
PARITY_SOURCE=mu_test_e2e scripts/parity_run.sh pgo --waves N --seeds 1 2 --bodies --out ...
```

These are the same harness and rules as on the seeded database ([parity.md](parity.md)). The harness finds its fixtures by role title, group code and query, never by a seeded row's id, so they resolve on the merged data too. Each result row carries `rs_ms`, Rust's time for that request.

The dev clone's `events` table has a `name` column (`varchar(75) NOT NULL`, no default) that db-scripts does not define. Neither server writes it, so creating an event fails on both with error 1364. That is a defect of the dev database, not of either server. Wave 4 runs with `PARITY_SETUP_SQL="ALTER TABLE events ALTER COLUMN name SET DEFAULT ''"`, which applies the change to both copies, as the seeded parity database has, so its event writes are compared. Rules that only real data needed are in `tools/paritylib/wave4/rules_real_data.py`.

## 3. Load

```sh
scripts/loadtest.sh BINARY [tools/loadtest.py args]
```

The script:
- copies `mu_test_e2e` to `mu_parity_load` and analyses it;
- starts the binary on port 8202 with the rate limits raised and the open-file limit at 65,536;
- holds an exclusive `quiet.lock`, so no build runs meanwhile.

`tools/loadtest.py` then runs four phases:

| Phase | What it does | What it records |
|---|---|---|
| Operations | Every read request of every parity wave (seed 1), one per name, for 2 s at 16 connections after a warm-up call | Throughput, p50, p95, p99 and max latency, the status mix, the server's CPU time per request and its peak RSS |
| Ramp | A mix of the fast, successful reads of one caller, at 1, 8, 32, 64, 128, 256 and 512 connections | The same figures at each step |
| Soak | The mix at 64 connections, in ten 30 s windows | RSS and MySQL `Threads_connected` sampled every 5 s, to show a leak or a growing pool |
| Spike | 10 s at 8 connections, 10 s at 1,024, 10 s at 8 | Errors, and how fast p99 recovers |

Results go to `bench/results/load.json`, with the machine's CPU, memory, kernel, MySQL version and the database pool size. The file is not committed (`.gitignore`): run on a copy of real data, its request paths name real accounts. Keep it outside the repository once the run is reported.
