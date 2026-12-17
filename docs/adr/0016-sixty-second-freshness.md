# 0016. Up to 60 s staleness is acceptable for boards, ranks and board pictures

- Status: Accepted (product owner, 2026-12-17: "yes")
- Date: 2026-12-17
- Deciders: product owner

## Context

The in-memory snapshot ([ADR 0006](0006-in-memory-ranked-snapshot.md)) and the new caches serve data that can be a little old. Django was not fresher: its cached top 20 could be up to 13 hours old, and its monthly college board was cached until a request missed.

## Decision

Up to 60 seconds of staleness is acceptable for:
- the student and college boards (all-time and monthly) and the profile rank and percentile, which are all read from the snapshot;
- the IG, campus and company mentor boards (a 60 s cache per board, single flight);
- profile pictures on the boards: a new or removed picture shows after the next snapshot.

Other caches are bounded separately:
- Wadhwani boards: 15 minutes, as in Django;
- karma feed: 1 hour per month;
- level catalogue: 1 minute;
- account state (suspension): 60 s, as in Django.

## Consequences

- Board routes never query MySQL on the request path.
- A user who just earned karma may wait up to a minute to see their new rank. The profile's own karma total is read live and is always current.
- The interval is one setting (`MULEARN_RS_BOARD_REFRESH_SECS`). Lowering it costs one set of board queries per interval per process.

## Alternatives considered

- **Invalidate on every karma write.** Karma is written by Django, the bot and Celery jobs, so Rust would have to see every write path. Polling once a minute is simpler and bounded.
