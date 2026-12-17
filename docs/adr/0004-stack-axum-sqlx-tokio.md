# 0004. Stack: Rust 2024, tokio, axum, sqlx (MySQL), moka, arc-swap

- Status: Accepted
- Date: 2026-12-16
- Deciders: migration lead

## Context

The service must:
- speak HTTP with the same JSON as Django;
- query MySQL with the same collation semantics;
- verify HS256 tokens and Django's PBKDF2 password hashes;
- call the authserver and Discord;
- hold in-memory caches.

It must not need `unsafe` code, and builds must be reproducible.

## Decision

| Need | Choice | Why |
|---|---|---|
| Language | Rust 1.100, edition 2024 | Memory safety without a garbage collector. `unsafe_code = "forbid"` in every crate. |
| Async runtime | tokio | The ecosystem default; axum, sqlx and reqwest build on it. |
| HTTP | axum 0.8 + tower-http | Extractors make authentication part of the handler signature ([ADR 0005](0005-deny-by-default-auth-extractor.md)). tower layers give request ids, timeouts, panic catching and tracing. |
| MySQL | sqlx 0.9, runtime queries, no compile-time database | Async, pooled, plain SQL. Compile-time checking would need a database at build time. Dynamic SQL is marked with `sqlx::AssertSqlSafe`. |
| Caches | moka (with single-flight `try_get_with`) | Bounded, TTL-based, and it stops stampedes. |
| Snapshot swap | arc-swap | Readers never block while a new leaderboard snapshot is swapped in. |
| Search | memchr `memmem` | SIMD substring search over one buffer per board. |
| Outbound HTTP | reqwest + rustls | No OpenSSL dependency. |
| Observability | tracing (JSON logs), metrics + Prometheus exporter | One request id across logs; per-route metrics. |
| Password hashes | pbkdf2 + hmac + sha2, constant-time compare | Django's `pbkdf2_sha256` and `pbkdf2_sha1`, checked against real Django vectors. |

Lints: clippy `all` and `pedantic` at warn with 0 warnings, and `missing_docs`. Formatting: rustfmt at 120 columns (`rustfmt.toml`).

## Consequences

- One binary, about 48 MB RSS under load, against 2.4 GB for 12 gunicorn workers.
- SQL is checked by integration tests on a real local MySQL, not by the compiler.
- Contributors need Rust. The crate layout ([architecture/overview.md](../architecture/overview.md)) keeps each domain small.

## Alternatives considered

- **actix-web.** Comparable speed, but its own actor runtime and less natural tower integration.
- **diesel or sea-orm.** ORMs hide the SQL that has to match Django's ordering and collation exactly.
- **Go or Node.** No memory-safety guarantee without a GC, and no `forbid(unsafe)`-style proof.
