# 0002. Keep the wire contract byte-compatible

- Status: Accepted
- Date: 2026-12-16
- Deciders: product owner, migration lead

## Context

Three clients read the API: the React dashboard, the Flutter mobile app (released through the app stores, so old versions stay in use for months) and the Discord bot. All of them parse the μLearn envelope `{hasError, statusCode, message:{general:[...]}, response}`. The dashboard refreshes its session when it sees HTTP 403 with `statusCode: 1000`. Field names are inconsistent (`total_karma` and `karma`, `campus_name` and `ig_name`), but clients depend on them.

## Decision

Every migrated route keeps, exactly:
- its URL, method and query parameters;
- the envelope and its key order;
- field names, nesting and value formats (each datetime field keeps the format it had);
- validation messages, in DRF's order and wording;
- the 403 + `statusCode: 1000` token rejection.

The only allowed differences are fixed latent bugs ([ADR 0003](0003-fix-dont-copy.md)) and two documented, harmless ones (D1, D2 in [wire-contract.md](../architecture/wire-contract.md)).

## Consequences

- No client changes during the migration. Old app versions keep working.
- Rust carries some of Django's oddities on purpose, such as two datetime formats and validation messages copied from DRF. `platform::form` exists to reproduce DRF's field rules.
- Cleaning up the contract (consistent names, a versioned API) is a separate project after the migration, with client releases.

## Alternatives considered

- **Clean up the contract while porting.** Every client would need a coordinated release per wave, and old app versions would break.
- **A translation layer in nginx.** That moves complexity into configuration that cannot be tested like code.
