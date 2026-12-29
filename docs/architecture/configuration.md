# Configuration

`mulearn-api` reads environment variables. If `MULEARN_RS_ENV_FILE` names a file, that file is loaded first, but a variable already set in the environment wins. This lets one `.env` drive Django and Rust during the cutover, with Rust-only overrides on top. [`.env.example`](../../.env.example) lists every setting with its default; copy it to `.env` (git-ignored) to run without Django's file. `RUST_LOG` and `MULEARN_RS_LOG_FORMAT` are read before the file is loaded, so they only work in the real environment.

Secrets (`SECRET_KEY`, `DATABASE_PASSWORD`, `DISCORD_WEBHOOK_LINK`, `PROTECTED_API_KEY`, `EMAIL_HOST_PASSWORD`, `DISCORD_BOT_TOKEN`) are wrapped in a type whose debug output is `<redacted>`, so they never reach logs.

## Shared with Django

| Variable | Required | Default | Use |
|---|---|---|---|
| `SECRET_KEY` | yes | | Verifies access tokens (HS256). Must equal Django's and the authserver's key. |
| `DATABASE_HOST` | no | `127.0.0.1` | MySQL host. |
| `DATABASE_PORT` | no | `3306` | MySQL port. |
| `DATABASE_USER` | yes | | MySQL user. |
| `DATABASE_PASSWORD` | no | empty | MySQL password. |
| `DATABASE_NAME` | yes | | Schema name. |
| `AUTH_DOMAIN` | no | empty | Authserver base URL for the login proxies and signup's token calls. |
| `PROTECTED_API_KEY` | no | unset | Key of the authserver's internal routes (Google signup's session and tokens by id). Without it a Google signup answers "Auth service is temporarily unavailable". |
| `BE_DOMAIN_NAME` | no | empty | Prefix of picture URLs (`{BE_DOMAIN_NAME}/muback-media/...`). |
| `MEDIA_PUBLIC_BASE_URL` | no (Django: yes) | empty | Prefix of media-asset image links (`<base>/v1/media/<media_id>`), served by the media worker. |
| `MEDIA_GRANT_PRIVATE_KEY` | no | unset | P-256 private key (PEM, `\n` escapes allowed) that signs upload grants (ES256). Held as a secret. |
| `MEDIA_GRANT_KEY_ID` | no | unset | The grant's `kid`; the worker picks its public key by it. |
| `MEDIA_WORKER_URL` | no | unset | Media worker base URL; https (http only on 127.0.0.1, for tests). |
| `MEDIA_SERVICE_SECRET` | no | unset | Shared secret: the worker's `X-Media-Service-Key` and the storage-key encryption (AES-256-GCM). Held as a secret. |

The four settings above and `MEDIA_PUBLIC_BASE_URL` go together: all five set turns the media worker on (the `media/` routes, covers on R2); none set leaves it off (covers on disk); any other mix stops startup with the missing names (never values).
| `LOGGER_DIR_PATH` | no (Django: yes) | unset | Folder of Django's `error.log`, `request.log` and `root.log`, which the error log viewer reads, patches and clears. Unset or empty: every log file is missing. |
| `FR_DOMAIN_NAME` | no | empty | Dashboard base URL, used in links the API builds. |
| `DISCORD_WEBHOOK_LINK` | no | unset | Bot sync webhook. Unset or empty means no messages are sent. |
| `RAZORPAY_ID`, `RAZORPAY_SECRET` | no | unset | The donate routes' Razorpay keys (the secret also checks Checkout signatures). Unset, every Razorpay call fails and is logged. |
| `REDIS_HOST`, `REDIS_PORT` | no | unset | Django's cache Redis. Rust uses database 1 there for one thing: bumping Django's IG-list cache version after an IG edit. |

## Rust only

| Variable | Default | Use |
|---|---|---|
| `MULEARN_RS_ENV_FILE` | unset | A `.env` file to load first. |
| `MULEARN_RS_BIND` | `127.0.0.1:8200` | Listen address. |
| `MULEARN_RS_DB_MAX_CONNECTIONS` | `32` | Size of the one MySQL pool. Django opened a connection per request. |
| `MULEARN_RS_DB_STATEMENT_TIMEOUT_MS` | `10000` | Server-side deadline for each SELECT (`max_execution_time`). |
| `MULEARN_RS_REQUEST_TIMEOUT_SECS` | `30` | Deadline for a whole request; past it the answer is 504. |
| `MULEARN_RS_TRUSTED_PROXIES` | `1` | Proxies in front of Rust that append to `X-Forwarded-For` (nginx alone: 1). The client address for rate limits is the entry this far from the right; `0` uses the socket peer and ignores the header. |
| `MULEARN_RS_THROTTLE_FACTOR` | `1` | Multiplies every per-client rate limit (public calendars, campus details, external user, coupon check). Load tests that send everything from one address raise it (`scripts/bench_wave1.sh`, `scripts/pgo_build.sh`); production leaves it at 1. `0` counts as 1. |
| `MULEARN_RS_OPENAPI` | `false` | Serves the OpenAPI description at `GET /api/v1/openapi.json` (python-decouple booleans). Off by default because it lists every route ([engineering/openapi.md](../engineering/openapi.md)). |
| `MULEARN_RS_BOARD_REFRESH_SECS` | `60` | How often the ranked leaderboard snapshot is rebuilt. This bounds how stale boards and profile ranks can be ([ADR 0016](../adr/0016-sixty-second-freshness.md)). |
| `MULEARN_RS_MEDIA_ROOT` | `media` | Directory of profile and cover pictures (Django's `MEDIA_ROOT`). |
| `MULEARN_RS_DJANGO_CACHE_REDIS` | from `REDIS_HOST`/`REDIS_PORT`, database 1 | Overrides the Redis URL of Django's cache: the IG-list version bump and the per-user role version. |
| `MULEARN_RS_ACCESS_SOURCE` | `code` | Which table decides permission checks: `code` (the code table and capability rows), `shadow` (the code decides, the grant tables are compared and each disagreement counted in `mulearn_access_shadow_mismatches_total`) or `grants` (the grant tables decide). Any other value stops the start ([permissions.md](../modules/platform/permissions.md#the-grant-tables-permission_grantsrs-permission_sourcers-permission_seedrs)). |
| `MULEARN_RS_ACCESS_GRANT_AREAS` | unset (every area) | With `MULEARN_RS_ACCESS_SOURCE=grants`: a comma list of permission areas (`voucher,location`) the grant tables decide; the code decides the rest. An unknown area, or a list without `grants`, stops the start. |
| `MULEARN_RS_GTA_RANK_URL` | `https://devfolio.vez.social/rank` | Where `public/gta-sandshore/` reads its college counts. Parity and benchmarks point it at the local fake. |
| `ORG_PARTNER_API_KEY` | unset | The key partners send as the `protectionKey` header to `protected/organisation/institutes/...`, compared in constant time. Unset refuses every caller. Never `PROTECTED_API_KEY`. |
| `MULEARN_RS_RAZORPAY_BASE_URL` | `https://api.razorpay.com` | Razorpay's API origin for the donate routes. Tests point it at their local fake. |
| `MULEARN_RS_LOG_FORMAT` | text | `json` for production logs on stdout. |
| `RUST_LOG` | `info` | Log filter, e.g. `warn,platform=info`. |

## Operational endpoints

| Path | Answer |
|---|---|
| `/healthz` | `ok` while the process runs. |
| `/readyz` | `ready` (200) when MySQL answers `SELECT 1` within 2 s, 503 otherwise. |
| `/metrics` | Prometheus text: `mulearn_http_requests_total{route,method,status}`, `mulearn_http_request_seconds{route,method}`, `mulearn_token_rejected_total{reason}`, `mulearn_internal_errors_total`, `mulearn_panics_total`, `mulearn_leaderboard_build_seconds`, `mulearn_leaderboard_build_failures_total`, `mulearn_db_release_timeouts_total` (connections closed because they did not answer within the release deadline), and `mulearn_webhook_{sent,failed,dropped,skipped}_total`. |

nginx should not expose `/metrics` publicly.

## The worker (`mulearn-worker`)

The worker reads every setting above that it uses (the database, `MULEARN_RS_DB_*`, `MULEARN_RS_ENV_FILE`, the log settings) and these. Its design is in [modules/worker](../modules/worker/README.md).

| Variable | Default | Use |
|---|---|---|
| `MULEARN_RS_CELERY_BROKER` | `REDIS_HOST`/`REDIS_PORT`, database 2 | The Celery broker (Django's `CELERY_BROKER_URL`). The API queues tasks there; the worker reads its list there. The worker does not start without one. |
| `MULEARN_RS_WORKER_ADDR` | `127.0.0.1:9201` | Listen address of the worker's `/healthz`, `/readyz` and `/metrics`. |
| `MULEARN_RS_WORKER_NAME` | `main` | This instance's name: its processing list is `<queue>:processing:<name>`, and a restart under the same name returns what it left unfinished. Stable and distinct per instance; 1-64 of `A-Z a-z 0-9 - _ .`. |
| `MULEARN_RS_WORKER_QUEUE` | `mulearn-rs` | The list it reads (`platform::celery::RUST_QUEUE`; Django routes moved tasks there). Same characters as the name. |
| `MULEARN_RS_WORKER_CONCURRENCY` | `4` | Handlers running at once in this instance (at least 1). |
| `MULEARN_RS_WORKER_DRAIN_SECS` | `25` | On SIGTERM or SIGINT, how long running handlers may finish before they are cancelled and their messages returned. Keep it below the orchestrator's kill timeout. |
| `MULEARN_RS_WORKER_SCHEDULER` | `true` | Whether this instance competes to lead the scheduler. |
| `MULEARN_RS_WORKER_SCHEDULE` | empty | The scheduled jobs the scheduler starts: a comma list of Celery task names (`mu_celery.org_aggregates_cron.refresh_org_aggregates, …`). Empty starts none, so deploying the worker changes nothing; a job moves when it leaves `CELERY_BEAT_SCHEDULE` and joins this list in the same deploy. A name that is not a scheduled job refuses the start. The jobs and their times are in [modules/worker](../modules/worker/README.md#scheduled-jobs). |
| `MULEARN_RS_WORKER_TASKS` | empty | Comma-separated Django task names that have moved to the worker. Read by the API and the worker: a listed name is queued on `mulearn-rs` instead of `celery` (`mulearn_rs.*` jobs always are). Change it in the same deploy as Django's `CELERY_TASK_ROUTES` ([moving a task](../modules/worker/README.md#moving-a-task-from-python)). |

The jobs read Django's own settings from the same `.env`:

| Variable | Default | Use |
|---|---|---|
| `EMAIL_HOST`, `EMAIL_PORT` | unset, `25` | The SMTP server of `send_email` and the Rust-only mails. Without `EMAIL_HOST` or `FROM_MAIL` a mail job fails without retry. |
| `EMAIL_USE_TLS`, `EMAIL_USE_SSL` | `False`, `False` | STARTTLS, or TLS from the first byte. Cast as booleans (python-decouple's words); both true stops the start. |
| `EMAIL_HOST_USER`, `EMAIL_HOST_PASSWORD` | unset | SMTP login, when the user is set. The password is a secret, never logged. |
| `FROM_MAIL` | unset | Sender of every mail. |
| `FR_DOMAIN_NAME` | empty | `base_url` in the mail templates. |
| `DISCORD_GUILD_ID`, `DISCORD_BOT_TOKEN` | unset | The guild `onboard_user` joins users to, and the bot token (a secret). Unset fails the job without retry. `MULEARN_RS_DISCORD_API` points the calls elsewhere. |
| `PUSH_ENABLED`, `FIREBASE_CREDENTIALS`, `MULEARN_RS_FCM_BASE_URL` | as for the API | The push jobs ([notify push](../modules/notify/push.md)). |
| `MULEARN_RS_MEDIA_ROOT` | `media` | Where the poster job stores the posters it fetches. |
| `MEDIA_CLEANUP_DRY_RUN` | `true` | Django's setting of the same name: the media cleanup job only counts and logs what it would expire and delete, calling nothing; `false` lets it run. The job also needs the five `MEDIA_*` settings above and logs and does nothing without them. The API ignores it. |

| Path | Answer |
|---|---|
| `/healthz` | `ok` while the process runs. |
| `/readyz` | `ready` (200) when MySQL answers `SELECT 1` and the broker `PING` within 2 s, 503 otherwise. |
| `/metrics` | `mulearn_worker_jobs_total{task,outcome}` (outcome `processed`, `failed`, `retried`, `dropped`, `held`), `mulearn_worker_dropped_total{task,reason}`, `mulearn_worker_job_seconds{task}`, `mulearn_worker_scheduled_total{task}`, and the gauges `mulearn_worker_queue_length`, `mulearn_worker_due_entries`, `mulearn_worker_in_flight`, `mulearn_worker_scheduler_leader`. A task name no handler serves is labelled `unknown`. |
