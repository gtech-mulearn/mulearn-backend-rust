# platform

The shared runtime every domain crate builds on. It has no business routes. It owns the rules that must be the same everywhere: the envelope, token checks, validation messages, paging, search, password hashes, picture URLs, Discord messages, the database pool and the HTTP layers.

Source: `crates/platform/src/`. Every file is under 400 lines and has module docs.

| Service | Files | Page |
|---|---|---|
| Envelope and errors | `envelope.rs` | [envelope-and-errors.md](envelope-and-errors.md) |
| Tokens and authentication | `token.rs`, `auth.rs` | [auth-and-tokens.md](auth-and-tokens.md) |
| Permissions and capabilities (reads and the audited grant writes) | `permission*.rs`, `capability*.rs` | [permissions.md](permissions.md) |
| Request bodies and field validation, Python's value rules, Django's date parsers | `form/`, `py.rs`, `dateparse.rs` | [forms.md](forms.md) |
| Django's alumni rule for a graduation year (`check_alumni_status`), shared by `users` and the college change | `alumni.rs` | module docs |
| Paging and search | `pagination.rs`, `search.rs` | [pagination-and-search.md](pagination-and-search.md) |
| Password hashes | `password.rs` | [passwords.md](passwords.md) |
| Pictures and uploaded files | `media/` | [media.md](media.md) |
| Uploads through the media worker (grants, purposes, the worker link) and serving the media root | `media_grants.rs`, `media_worker.rs`, `media_attach.rs`, `config_media.rs`, `media/serve.rs` | [media.md](media.md) |
| Spreadsheet uploads and downloads | `sheet.rs`, `sheet_rows.rs` (import rows under row 1's headers, within limits), `csv_export.rs` | [media.md](media.md#spreadsheets-sheetrs) |
| QR codes as PNG images, drawn in memory | `qr.rs`, `qr/`, `png.rs` | module docs |
| Push sends through FCM's HTTP v1 API (service account read on first send, never logged; `MULEARN_RS_FCM_BASE_URL`) | `fcm.rs` | module docs |
| One-page PDFs with the standard Helvetica fonts, text and lines, no dependency (the donation receipt) | `pdf/` | module docs |
| Wallet karma, the one writer (column updates in the caller's transaction) | `wallet.rs` | module docs |
| Discord sync messages | `webhook.rs` | [webhooks.md](webhooks.md) |
| Audit rows, Celery hand-off | `audit.rs`, `audit_action.rs`, `celery.rs` | [audit-and-celery.md](audit-and-celery.md) |
| Configuration, database, shared state, bind values, listed job postings | `config.rs`, `db.rs`, `state.rs`, `sql.rs`, `jobs.rs` | [database-and-state.md](database-and-state.md) |
| HTTP layers, logs, metrics, time; the fallbacks' `Unrouted` mark | `http.rs`, `telemetry.rs`, `time.rs` | [http-and-telemetry.md](http-and-telemetry.md) |
| OpenAPI building blocks: envelope schemas, shared refusals, the base document, document checks | `openapi.rs`, `openapi_check.rs` | [engineering/openapi.md](../../engineering/openapi.md) |

## Roles

`platform` decides two things about the caller:
- whether a valid access token names an active account (`AuthUser`, `MaybeUser`, `MaybeUserStrict`);
- whether the caller holds a named permission, and where (`Permissions`, [permissions.md](permissions.md)). Grants come from verified role links in the database.

The token's `roles` claim is parsed but never used for access ([ADR 0005](../../adr/0005-deny-by-default-auth-extractor.md), [ADR 0021](../../adr/0021-permissions-named-in-code-roles-as-data-later.md)).

## Depends on

tokio, axum, tower-http, sqlx, moka, reqwest (rustls), redis (one Django cache key), serde_json (with `preserve_order`, and `float_roundtrip` so a parsed float is the exact double Python would read), tracing, metrics, pbkdf2/hmac/sha2, memchr, unicode-normalization, aws-lc-rs (RS256 signing of the FCM token request, ES256 upload grants, AES-256-GCM storage keys; already rustls's crypto).
