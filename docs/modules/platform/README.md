# platform

The shared runtime every domain crate builds on. It has no business routes. It owns the rules that must be the same everywhere: the envelope, token checks, validation messages, paging, search, password hashes, picture URLs, Discord messages, the database pool and the HTTP layers.

Source: `crates/platform/src/`. Every file is under 400 lines and has module docs.

| Service | Files | Page |
|---|---|---|
| Envelope and errors | `envelope.rs` | [envelope-and-errors.md](envelope-and-errors.md) |
| Tokens and authentication | `token.rs`, `auth.rs` | [auth-and-tokens.md](auth-and-tokens.md) |
| Request bodies and field validation | `form.rs` | [forms.md](forms.md) |
| Paging and search | `pagination.rs`, `search.rs` | [pagination-and-search.md](pagination-and-search.md) |
| Password hashes | `password.rs` | [passwords.md](passwords.md) |
| Pictures | `media.rs` | [media.md](media.md) |
| Discord sync messages | `webhook.rs` | [webhooks.md](webhooks.md) |
| Configuration, database, shared state | `config.rs`, `db.rs`, `state.rs` | [database-and-state.md](database-and-state.md) |
| HTTP layers, logs, metrics, time | `http.rs`, `telemetry.rs`, `time.rs` | [http-and-telemetry.md](http-and-telemetry.md) |

## Roles

`platform` decides only two things about the caller:
- whether a valid access token names an active account (`AuthUser`);
- nothing else. Roles are read by domain crates, from verified role links in the database, when a route needs them.

The token's `roles` claim is parsed but never used for access ([ADR 0005](../../adr/0005-deny-by-default-auth-extractor.md)).

## Depends on

tokio, axum, tower-http, sqlx, moka, reqwest (rustls), redis (one Django cache key), serde_json (with `preserve_order`), tracing, metrics, pbkdf2/hmac/sha2, memchr, unicode-normalization.
