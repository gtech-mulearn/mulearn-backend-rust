# Code standards

These rules apply to every change, by a person or an agent. `scripts/check.sh` enforces the mechanical ones; review enforces the rest.

## Toolchain and lints

- Rust edition 2024. The minimum Rust version is in `Cargo.toml` (`rust-version`). The stack is tokio, axum and sqlx on MySQL ([ADR 0004](../adr/0004-stack-axum-sqlx-tokio.md)).
- **No `unsafe`.** The workspace lint is `unsafe_code = "forbid"`, and every crate root also says `#![forbid(unsafe_code)]`. Keep both.
- **rustfmt at 120 columns** (`rustfmt.toml`). Run `cargo fmt --all`; never format by hand against it.
- **clippy `all` and `pedantic` with zero warnings.** The few lints the workspace allows are listed in `Cargo.toml` under `[workspace.lints.clippy]`. A local `#[allow(...)]` needs a comment that says why the lint is wrong in that place. Never allow a whole lint group.
- **`missing_docs` warns**, and warnings fail the check: every public item has a `///` comment.

## File and function size

- **A file has at most 400 lines**, tests included. `scripts/check.sh` fails on a longer one.
- Split by feature, not by kind. A crate is a set of feature files (`read.rs`, `write.rs`, `form.rs`, `store.rs`, `export.rs`, …). A feature that outgrows one file becomes a folder (`import/mod.rs`, `import/check.rs`).
- Put a module's unit tests in a sibling file when they would push it past the limit:
  ```rust
  #[cfg(test)]
  #[path = "media_attach_tests.rs"]
  mod tests;
  ```
- A function does one thing. Prefer early returns and `let … else` to nesting; more than three levels of nesting is a sign to extract a function.
- **DRY.** When a second crate needs the same rule, move it to `platform` (or to the crate that owns the rule) and call it from both. Examples of shared rules: one search rule (`platform::search`), one wallet writer (`platform::wallet`), one paged list (`platform::paged`), one event visibility rule (`events`).

## Documentation in code

- Each crate root starts with a `//!` header: what the crate ports, a table of its routes (route, methods, Django view), and the rules it enforces, with their latent-bug ids. `crates/vouchers/src/lib.rs` is a good model.
- Every public function has a `///` comment that states what it returns and when it fails. Give pure public functions a runnable example: the example is also a test (`cargo test --doc`).
- Comments say why, not what. Name the Django source a rule comes from as `file.py:line`, and the latent-bug id next to the code that fixes it (`W5-KV-2`).
- Texts that users see (messages, mail subjects) are constants near their use, copied exactly from Django unless a recorded fix changes them.

## Naming

- Crates are named after the domain (`vouchers`, `circles`), files after the feature, handlers after the action (`list`, `create`, `edit`, `remove`, `export`).
- A crate's state is `<Domain>State` and holds `core: platform::Core` plus anything the domain owns (limiters, caches).
- Constants are `SCREAMING_SNAKE_CASE`; a route prefix is `PREFIX`.
- Tests are named as sentences about behaviour: `request_ids_are_kept_only_when_safe`, `publish_lists_every_missing_field`.

## Errors

- A handler returns `ApiResult<Response>` and answers with `envelope::ok(...)` or an `ApiError`. The `ApiError` constructors (`bad`, `bad_fields`, `bad_general`, `coded`, `internal`) and variants map one-to-one to the answers Django sent; see [envelope-and-errors.md](../modules/platform/envelope-and-errors.md).
- Database and other internal errors become `ApiError::Internal` through `?`. The client gets the generic 500 envelope with an `error_id`; the log gets the cause under the same id. Never put an internal error's text in a response.
- **No `unwrap()` or `expect()` on anything a request, the database, the network or the clock can influence.** `expect` is allowed only for a true invariant, with the reason as its message (`expect("a valid offset")`).
- A handler never panics on purpose. A panic is caught, answered as a 500 and counted (`mulearn_panics_total`), but it is still a bug.

## Types

- Parse at the boundary: a form module turns the request body into a checked struct, and everything after works with that struct, not with raw JSON.
- Use enums for closed sets (purposes, kinds, states) and newtypes where mixing two ids would be a bug.
- Mark values that must be acted on with `#[must_use]` and a reason, as `db::Locked` (refuse an account erased while you waited) and `notify::dispatch::Outbox` (commit it so badges drop and pushes are queued) do.
- Avoid bare `bool` parameters whose meaning is unclear at the call site; use an enum.

## Async and blocking work

- Never block the runtime. CPU-heavy or blocking work (password hashing, image, PDF and spreadsheet work, large compression) runs in `tokio::task::spawn_blocking`; `password::make_async` is the pattern.
- Every outbound call goes through the shared client (`core.http`), which has timeouts. Every SQL statement runs under the pool's per-statement deadline. A handler as a whole runs under the request deadline (`MULEARN_RS_REQUEST_TIMEOUT_SECS`).
- Spawned tasks that log must carry the request's tracing span (`.instrument(Span::current())`), so their log lines keep the request id.

## SQL

- sqlx with bound parameters only. Never format a request value into SQL text. Build a dynamic `WHERE` with `platform::sql` (it collects bound `Arg`s).
- Select only the columns you use. Keep a feature's queries in its own files (`read.rs`, `store.rs`), not in handlers.
- Quote reserved or risky names in backticks: `` `user` ``, `` `lead` ``.
- **Compare in Rust anything that must match exactly.** The database collation (`utf8mb4_0900_ai_ci`) folds case and accents, so `WHERE email = ?` or a role title match in SQL can match the wrong row. Fetch, then compare in Rust, as `platform::permission` does for role titles.
- MySQL 8.4 traps that have bitten this codebase:
  - write `(EXISTS (...)) = 1`, not a bare `EXISTS`, around a correlated `JSON_TABLE`: the bare form runs once for the whole query;
  - never put `COLLATE` in a `FOR UPDATE` query: it defeats the index, so the query scans and locks the whole table;
  - Django's default order follows whichever index MySQL picks: when a test pins Django's order, give Rust an explicit `ORDER BY` with an id tie-breaker.
- Avoid N+1 queries. A list reads its rows and each relation in a fixed number of queries; see [patterns.md](patterns.md#reads).

## Logging

- Use `tracing` with structured fields (`tracing::warn!(error = %err, purpose, "verification code not queued")`), not formatted strings.
- **Never log** secrets, tokens, passwords, verification codes, request bodies or full email addresses. Mask an address (`email_verification::address::mask`). Celery arguments that hold personal data are sent with `.hidden()`.
- Levels: `error` means a person must act; `warn` means degraded or refused work; `info` is the one access line per request and lifecycle events; `debug` is for development.

## Dependencies

- Declare versions once, under `[workspace.dependencies]`, with the fewest features that work; crates use `dep.workspace = true`.
- Prefer the standard library and the dependencies already in the workspace. A new crate needs a reason in the commit message (what it does that existing code cannot, and its maintenance and `unsafe` footprint).

## Scripts and Python tools

- Shell scripts in `scripts/` start with a comment that shows their usage, and run with `set -euo pipefail` (or `set -uo pipefail` when they collect failures, as `check.sh` does).
- Python tools in `tools/` use the standard library where they can. Their tests are `tools/test_*.py` (unittest), and `scripts/check.sh` runs them.
