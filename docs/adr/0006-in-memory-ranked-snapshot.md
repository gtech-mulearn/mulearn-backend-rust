# 0006. Serve boards and ranks from an in-memory snapshot rebuilt every 60 s

- Status: Accepted
- Date: 2026-12-16
- Deciders: migration lead; freshness bound accepted by the product owner in [ADR 0016](0016-sixty-second-freshness.md)

## Context

Measured on `dev` with 50,000 users and 374,000 karma logs:
- every paged or searched student board ran `ROW_NUMBER()` over all eligible students: 2–7 s per request;
- the cold monthly college board took 72–75 s, with no stampede guard;
- every profile view counted wallets twice (rank and percentile): 1.7 s at p50.

The same ranking was recomputed by every request.

## Decision

- One background task per process builds a `Snapshot` every 60 s:
  - the all-time and monthly student boards, the all-time and monthly college boards;
  - the first college of each student;
  - every wallet's karma, sorted;
  - the peer groups (Mentors, Enablers, everyone else) for profile ranks.
- Boards are stored as columns (struct of arrays): ids, muids, names, karma, institution index, and whether the user has a picture. All board searches go into one folded text buffer per board, which `memmem` scans with SIMD.
- The snapshot is swapped in atomically (arc-swap). Readers never wait. A failed rebuild keeps the previous snapshot.
- Until the first build finishes, readers wait (bounded) instead of each running the queries.
- The four default top-20 responses are serialized once per snapshot and served as bytes.
- Profile rank and percentile are binary searches over the snapshot's sorted columns.

## Consequences

- Board requests take 0.1–0.7 ms at p50, against 4 ms–7 s on Django. A profile view no longer scans the wallet table.
- Data is up to one interval old (60 s by default, `MULEARN_RS_BOARD_REFRESH_SECS`). Django's cached top 20 could be up to 13 hours old.
- Memory grows with the boards: about 48 MB peak RSS in total at 50,000 users.
- Each process builds its own snapshot. With several processes, each runs the board queries once a minute, which is cheap (one aggregate query per board).

## Alternatives considered

- **Redis-cached board pages.** Every page and search combination is its own key, so it is hard to invalidate, and the first request still pays the full query.
- **A materialized rank column in MySQL.** It needs a schema change ([ADR 0007](0007-shared-database-no-schema-changes.md)) and a writer that Django does not have.
