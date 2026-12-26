# Production readiness: the definition of done

A change is done when every item that applies is true. Reviewers, human or agent, check against this list.

## Correct

- [ ] The route keeps the wire contract: URL, method, envelope, field names, formats and Django's texts ([wire-contract.md](../architecture/wire-contract.md)). Any deliberate difference is listed with an id in the module page's table of differences ("Differences from Django" or "Changes from Django").
- [ ] Null, empty, missing and wrong-type inputs answer as Django did (DRF sends `null` for `None`; Python's truthiness rules apply where Django used them).
- [ ] Order is deterministic; pagination returns every row exactly once.
- [ ] Time is computed in UTC; dates shown to users follow the module doc.

## Secure

- [ ] The handler's extractor is chosen on purpose: `AuthUser`, `MaybeUser`, `MaybeUserStrict` or none ([ADR 0005](../adr/0005-deny-by-default-auth-extractor.md)).
- [ ] Authorisation asks for a named permission, and `platform::permission::RULES` and [permission-matrix.md](../roles/permission-matrix.md) agree.
- [ ] Rows the caller may touch are selected by the caller's id or scope, not by ids from the request.
- [ ] Every input has limits (length, range, size, count); uploads and spreadsheets are bounded.
- [ ] No SQL text is built from request values.
- [ ] No secret, token, password, code or full email address reaches a log line or a response it should not.
- [ ] Exact matches (emails, titles, codes) are compared in Rust, not by the folding collation.
- [ ] Outbound calls go only to configured base URLs, with timeouts.
- [ ] Public text (docs, comments, commit message) names any security defect by number only.

## Consistent data

- [ ] Each write is one transaction; rows read and then written are locked, in the documented order (user row first).
- [ ] An account suspended or erased while the write waited is refused (`Locked::Gone`).
- [ ] Staff writes leave an audit row in the same transaction; karma moves only through the wallet writer.
- [ ] Jobs, mails and pushes start after the commit, and job handlers are idempotent.
- [ ] No schema change in this repository. A needed change is an alter in `db-scripts` with a stable id, and the dependent code is safe before and after the alter runs.

## Fast and bounded

- [ ] No N+1 queries: the number of queries does not grow with the number of rows.
- [ ] New queries on large tables use an index (check with `EXPLAIN` on a local copy).
- [ ] Large outputs stream; memory does not grow with the result size.
- [ ] Blocking or CPU-heavy work runs off the async runtime.
- [ ] Performance-sensitive changes have a before-and-after benchmark on snapshot binaries, with nothing compiling during the run.

## Resilient

- [ ] A failing dependency (Redis, the authserver, a partner API, the mail queue) gets a defined answer, usually a 503 with the route's text, never a panic or a hang.
- [ ] Retries happen only for idempotent work, with a bound.
- [ ] Start-up refuses invalid configuration instead of failing on the first request.

## Observable

- [ ] Log lines carry the request id (spawned tasks keep the request span) and structured fields.
- [ ] Unexpected failures go through `ApiError::Internal`, so they get an `error_id` and a log line.
- [ ] Background jobs log their task id; failures say what was skipped or retried.

## Tested

- [ ] `scripts/check.sh` passes, with the API tests configured.
- [ ] Every new or changed function has a test in the same commit, and hand mutation shows the tests catch wrong code ([testing.md](testing.md#hand-mutation)).
- [ ] Routes have API tests for access, exact bodies, refusals and rows written; racing writes have a burst test.
- [ ] Parity ran (seeds 1 and 2) when a route with a Django twin changed behaviour: 0 REGRESSION ([testing.md](testing.md#when-parity-is-required)).

## Documented and operable

- [ ] In a crate with an OpenAPI description, the route's `#[utoipa::path]` says what it does now, its API tests call `conforms`, and `docs/api/openapi.json` is regenerated ([openapi.md](openapi.md)).

- [ ] The module page under `docs/modules/<crate>/` describes the routes, rules, roles, data and differences as they now are.
- [ ] A decision that others must follow has an ADR; a new setting is in [configuration.md](../architecture/configuration.md).
- [ ] A route that moves from Django has its nginx lines and rollback in [cutover-and-rollback.md](../operations/cutover-and-rollback.md).
- [ ] Risky changes (authentication, permissions, money or karma, deletion, data moves) had an independent review before they were pushed.
