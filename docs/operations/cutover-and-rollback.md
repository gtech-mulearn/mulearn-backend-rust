# Cutover and rollback

Rust runs beside Django on the same MySQL database, with no schema change and no data migration ([ADR 0001](../adr/0001-rust-beside-django-route-by-route.md), [ADR 0007](../adr/0007-shared-database-no-schema-changes.md)). nginx chooses the backend per method and path. Moving a route, or moving it back, is a one-line change.

## nginx map (wave 0)

```nginx
upstream django { server 127.0.0.1:8000; keepalive 32; }
upstream rust   { server 127.0.0.1:8200; keepalive 64; }

# Regexes are tried in order and the first match wins: keep the Django exceptions above the Rust lines.
map "$request_method $uri" $mulearn_backend {
    default                                                                        django;
    "~^GET /api/v1/leaderboard/wadhwani-"                                          django;  # retired, not ported (ADR 0020)
    "~^GET /api/v1/leaderboard/"                                                   rust;
    "~^POST /api/v1/auth/(user-authentication|google-mobile|apple-mobile|refresh-token)/$" rust;
    "~^(GET|PATCH) /api/v1/dashboard/profile/$"                                    rust;  # DELETE: see "Held on Django" below
    "~^GET /api/v1/dashboard/profile/(user-profile|user-log|get-user-levels|socials)/([^/]+/)?$" rust;
    "~^PUT /api/v1/dashboard/profile/socials/edit/$"                               rust;
    "~^PUT /api/v1/dashboard/profile/share-user-profile/$"                         rust;  # the other methods: 4d lines below
    "~^POST /api/v1/dashboard/profile/change-password/$"                           rust;  # passwords stored as typed (ADR 0014)
    "~^(GET|PATCH) /api/v1/dashboard/profile/ig-edit/$"                            rust;
    "~^GET /api/v1/dashboard/profile/(karma-feed|user-level-feed)/$"               rust;
    "~^GET /api/v1/dashboard/profile/badges/[^/]+$"                                rust;
    # cover-pic/: see "Held on Django" below
}

log_format mulearn '$remote_addr [$time_local] "$request" $status $body_bytes_sent '
                   '$request_time rid=$request_id backend=$mulearn_backend';

location /api/ {
    proxy_pass http://$mulearn_backend;
    proxy_set_header X-Request-Id $request_id;   # overwrites any id the client sent (ADR 0018)
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;  # Rust's rate limits key on the last entry
    proxy_hide_header X-Request-Id;              # one copy on the response, from either backend
    add_header X-Request-Id $request_id always;
    access_log /var/log/nginx/mulearn-api.log mulearn;
}
```

- **Request ids** ([ADR 0018](../adr/0018-request-id-on-every-request.md)): nginx makes one id per request, sends it to whichever backend serves the route, logs it with the backend's name and returns it to the client. Rust keeps it and logs it on every line; Django does not log it, so for Django routes nginx's log is the record.
- **CORS** ([ADR 0019](../adr/0019-cors-and-security-headers-as-django.md)): nginx adds no CORS headers. Both backends send their own, and two `access-control-allow-origin` headers would make browsers refuse the answer. Preflights (`OPTIONS`) match no Rust line, so Django answers them; it answers every path the same way Rust does.
- **Client address:** nginx appends the address it received the request from to `X-Forwarded-For`. Rust takes the client to be the N-th entry from the right, where N is `MULEARN_RS_TRUSTED_PROXIES` (1 when nginx is the only proxy; add one for each proxy or load balancer in front of nginx that also appends). With N too low, every client shares the proxy's rate-limit bucket; with N too high, a client can choose its own address. Entries further left are written by the client and never used ([client IP](../modules/platform/http-and-telemetry.md#client-address-and-rate-limits)).
- **Ops routes:** `/healthz`, `/readyz` and `/metrics` are outside `/api/`, so this block does not expose them. The load balancer and Prometheus reach Rust's port directly.

## nginx lines for sub-wave 4d

Sub-wave 4d ported the routes waves 0 to 3 left on Django (22 operations). They go into the same map, below the wave 0 lines; no Django exception covers them. `PATCH user-preferences/` failed on every call in Django and answers 405 in Rust, so it moves too.

```nginx
    "~^GET /api/v1/dashboard/profile/share-user-profile/$"                         rust;  # ADR 0013
    "~^(GET|PUT) /api/v1/dashboard/profile/share-user-profile/[^/]+/$"             rust;  # ADR 0013
    "~^GET /api/v1/dashboard/profile/(rank|permute|qrcode-get)/[^/]+/$"           rust;  # ADR 0013
    "~^(GET|POST) /api/v1/dashboard/profile/userterm-approved/[^/]+/$"            rust;
    "~^(GET|PATCH) /api/v1/dashboard/profile/user-preferences/$"                  rust;  # PATCH: 405 (W2-REG-1)
    "~^POST /api/v1/register/(lc/user-validation|email-verification)/$"           rust;
    "~^GET /api/v1/register/user-(country|state|zone)/$"                          rust;
    "~^GET /api/v1/public/beat-test-count/$"                                       rust;  # ADR 0027
    "~^GET /api/v1/dashboard/ig/csv/$"                                             rust;
    "~^GET /api/v1/dashboard/task/(csv|base-template)/$"                           rust;
    "~^POST /api/v1/dashboard/task/import/$"                                       rust;
    "~^POST /api/v1/dashboard/achievement/bulk-claim/$"                            rust;
    "~^POST /api/v1/push/admin/campaigns/[^/]+/send/$"                             rust;
    "~^POST /api/v1/push/admin/test/$"                                             rust;
```

Before these lines move:
- `BACKEND_API_KEY` is in Rust's environment (`bulk-claim/`), and `FIREBASE_CREDENTIALS` too when push is on (`send/` and `test/`; Rust reads the service account only when a test push is sent).
- Rust reaches Django's cache (`beat-test-count/` reads the beat's counter there) and the Celery broker (`bulk-claim/` and `send/` queue Django's tasks).

## Held on Django

Rust serves these too, but nginx keeps them on Django until a condition outside this repository is met:

| Route | Moves when |
|---|---|
| `dashboard/profile/cover-pic/` (GET, POST, DELETE) | covers move to the R2 media worker ([ADR 0015](../adr/0015-covers-move-to-r2-media-worker.md)); wave 5's media module |
| `DELETE dashboard/profile/` (the soft delete, [ADR 0012](../adr/0012-account-deletion-is-soft-delete.md)) | a client sends the new flow ([accounts/delete.md](../modules/accounts/delete.md#cutover)) |
| `POST register/` (signup) | the dashboard sends the email verification token, and the authserver `email_verified` ([signup.md](../modules/accounts/signup.md#cutover)) |
| `GET register/connect-discord/` | the dashboard takes its URL from `connect-discord/start/` and sends back `state` ([accounts](../modules/accounts/README.md#cutover-the-discord-link)) |

Not ported: the retired routes (Wadhwani, [ADR 0020](../adr/0020-wadhwani-is-retired.md); the public learning-circle routes, [ADR 0022](../adr/0022-public-learning-circle-routes-retired.md); hackathon, [ADR 0035](../adr/0035-hackathon-module-retired.md); Launchpad), wave 5's domains, and `/api/schema/`, `/api/docs/` and `/api/redoc/`, which wait for the owner. nginx keeps sending them to Django by its `default`.

## Before the first route moves

- **The same `SECRET_KEY`.** Rust needs the `SECRET_KEY` that the authserver signs with, and the same database credentials, as Django ([configuration.md](../architecture/configuration.md)).
- **The Django Redis connection.** Rust bumps Django's IG-list cache version after ig-edit, so Django's cached IG lists stay correct, and reads and bumps Django's per-user role version, so a role change in either system takes effect in both at once.
- **`MULEARN_RS_TRUSTED_PROXIES`** matches the number of proxies that append to `X-Forwarded-For` (see above).
- **`MULEARN_RS_THROTTLE_FACTOR`** is unset or 1. A higher value is for load tests only: it multiplies every per-client limit.
- **`/readyz` answers `ready`.** Point the load balancer's health check at it.
- **Monitoring.** Scrape `/metrics` and alert on:
  - `mulearn_http_requests_total` with status 5xx;
  - `mulearn_internal_errors_total`;
  - `mulearn_leaderboard_build_failures_total`;
  - `mulearn_db_release_timeouts_total` (a steady rise means requests are often cancelled in the middle of queries);
  - `mulearn_webhook_dropped_total`;
  - `mulearn_panics_total`.

## Order

1. **Public reads:** the leaderboard boards and the public profile reads. Watch `/metrics` and the error logs for a day.
2. **Authenticated reads:** own profile, logs, levels, socials, the IG list, the feeds.
3. **Writes:** profile PATCH, socials edit, share, ig-edit, then change-password.

Each step is one deploy of the map. Keep every earlier line in place.

## Watching a moved route

| Signal | Where | Expect |
|---|---|---|
| Error rate | `mulearn_http_requests_total{status=~"5.."}` per route | At or below Django's for the same route |
| Latency | `mulearn_http_request_seconds` per route | p99 well below Django's; see the [performance report](../performance/README.md) |
| Board freshness | `mulearn_leaderboard_build_seconds`, `..._failures_total` | A build every 60 s, no failures |
| Discord sync | `mulearn_webhook_sent_total`, `..._failed_total`, `..._dropped_total` | Sent grows with writes; dropped stays 0 |
| Token refusals | `mulearn_token_rejected_total` | No jump after the move |

Every response carries `x-request-id`. Search the JSON logs by that id.

## Rollback

Delete or comment out the route's line in the map and reload nginx (`nginx -s reload`). Both servers use the same database, so a rollback loses no data. Requests already in flight finish on the server that took them.

**Behaviour that changes on rollback:**
- **The latent-bug fixes stop applying.** For example, the monthly board counts unapproved karma again, and the concurrency-safe writes go back to Django's statements.
- **Boards come back from Django's own caches,** which refresh less often than Rust's 60 s snapshot.
- **Webhook messages queued in Rust's memory are lost** if Rust is stopped at the same time. Roll back the map first, then stop the process.
