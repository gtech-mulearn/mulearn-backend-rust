# leaderboard

The public leaderboards: students and colleges (all-time and this month), the Wadhwani programme boards, and the mentor boards of one interest group, campus or company. The crate also owns the ranked snapshot that the profile module reads for a person's rank and percentile.

Source: `crates/leaderboard/src/`, about 1,600 lines in nine files, unit tests included. Integration tests: `crates/server/tests/api/leaderboard.rs`.

## Routes

All nine routes are `GET` and **public**: no handler takes `AuthUser`, so a token, valid or not, is ignored (see [access words](../README.md#access-words-used-everywhere)). Other methods get 405.

| Method | Path (under `/api/v1/`) | Access | Served from | Page |
|---|---|---|---|---|
| GET | `leaderboard/students/` | public | snapshot | [boards.md](boards.md) |
| GET | `leaderboard/students-monthly/` | public | snapshot | [boards.md](boards.md) |
| GET | `leaderboard/college/` | public | snapshot | [boards.md](boards.md) |
| GET | `leaderboard/college-monthly/` | public | snapshot | [boards.md](boards.md) |
| GET | `leaderboard/wadhwani-college/` | public | SQL, cached 15 min | [wadhwani.md](wadhwani.md) |
| GET | `leaderboard/wadhwani-zonal/` | public | SQL, cached 15 min | [wadhwani.md](wadhwani.md) |
| GET | `leaderboard/ig-mentor/{id}/` | public | SQL, cached 60 s per id | [mentor.md](mentor.md) |
| GET | `leaderboard/campus-mentor/{id}/` | public | SQL, cached 60 s per id | [mentor.md](mentor.md) |
| GET | `leaderboard/company-mentor/{id}/` | public | SQL, cached 60 s per id | [mentor.md](mentor.md) |

The four snapshot boards take `pageIndex`, `perPage` and `search`. Without any of them they return the top 20; with any of them, `{data, pagination}` with full-board ranks. The Wadhwani and mentor routes ignore the query string.

The snapshot itself, and the profile rank and percentile rules built on it, are on [snapshot-and-rank.md](snapshot-and-rank.md).

## The snapshot, in short

Django ranked the whole all-time board with a SQL window function on every paged or searched request. Rust ranks once a minute and serves every request from memory ([ADR 0006](../../adr/0006-in-memory-ranked-snapshot.md)).

- One background task per process (`refresh.rs`) builds a `Snapshot` every 60 s (`MULEARN_RS_BOARD_REFRESH_SECS`).
- A build runs eight queries at once, then stores each board as columns (a structure of arrays). A student board keeps ids, muids, names, karma, an institution index and a picture flag per row; a college board keeps ids, codes, titles, karma and a student count. Each board also gets one folded search buffer.
- The new snapshot is swapped in with `arc-swap`. Readers load a pointer: they never lock and never query MySQL.
- The four default top-20 responses are serialized once per build and served as bytes.
- A failed build keeps the last good snapshot. Until the first build ends, readers wait for it (bounded) instead of running the queries themselves.
- Data is at most about one interval old. The product owner accepted this ([ADR 0016](../../adr/0016-sixty-second-freshness.md)).

## Data flow

```
MySQL ─────────────────── 8 queries ─┐
MEDIA_ROOT/user/profile/ ─ 1 listing ┤   every 60 s, or at once when a
                                     │   request sees a new UTC month
                                     ▼
                       refresh.rs: Snapshot::load
                                     │ store
                                     ▼
                         ArcSwapOption<Snapshot>
                                     │ lock-free load
              ┌──────────────────────┴───────────────────────┐
              ▼                                              ▼
 students/, students-monthly/,                  profile crate, user-profile/
 college/, college-monthly/                     routes: rank, percentile
 → prepared top-20 bytes,
   or search + page slice

MySQL ─ on cache miss ─▶ mentor.rs   ─▶ moka, 60 s, key (scope, id) ─▶ envelope bytes
MySQL ─ on cache miss ─▶ wadhwani.rs ─▶ moka, 15 min, 2 keys        ─▶ envelope bytes
```

The leaderboard never writes to the database.

## Files

| File | What it holds |
|---|---|
| `lib.rs` | Router, `LeaderboardState`, the nine handlers, the Wadhwani and mentor caches. |
| `boards.rs` | Row shapes and key order, the top-20 and paged responses, `TopBodies` (prepared bytes). |
| `snapshot.rs` | `Snapshot`, the column boards `StudentBoard` and `CollegeBoard`, `Institutions`, and `Snapshot::load`. |
| `refresh.rs` | `Boards`: the refresher task, the arc-swap holder, the first-build wait, retry backoff, build metrics. |
| `repo.rs` | The eight SQL queries a build runs, with eligibility and ordering. |
| `peers.rs` | Wallet sort keys and the Mentor, Enabler and "others" rank groups for profile ranks. |
| `haystack.rs` | The folded search buffer of a board and its SIMD substring scan. |
| `mentor.rs` | Interest group, campus and company mentor boards. |
| `wadhwani.rs` | Wadhwani college and zone boards. |

## Roles

No route checks the caller's roles. The roles of the people listed decide who appears:

| Board | Who appears |
|---|---|
| Student boards | Users with a `Student` role link and a College membership, in the Discord guild, not suspended. See [boards.md](boards.md#who-is-on-the-student-boards). |
| College boards | Every College organization (all-time); Colleges whose members earned karma this month (monthly). No role is read. |
| Mentor boards | Active mentors with an active scope grant on an approved application. The `Mentor` role link is not read. See [mentor.md](mentor.md#roles). |
| Wadhwani boards | Programme karma of users with a `Student` role link and a College membership, in the Discord guild. See [wadhwani.md](wadhwani.md#roles). |
| Profile rank | `Mentor` and `Enabler` role links pick the comparison group. See [snapshot-and-rank.md](snapshot-and-rank.md#profile-rank). |

The role catalogue is in [roles/](../../roles/README.md).

## Configuration and metrics

| Setting or metric | Meaning |
|---|---|
| `MULEARN_RS_BOARD_REFRESH_SECS` (default 60) | Time between snapshot builds. See [configuration.md](../../architecture/configuration.md). |
| `MULEARN_RS_MEDIA_ROOT` | Root of the picture files the snapshot lists. See [media.md](../platform/media.md). |
| `mulearn_leaderboard_build_seconds` | Histogram: duration of each successful build. |
| `mulearn_leaderboard_build_failures_total` | Counter: failed builds. |

## Depends on

`platform` (envelope, paging, search folding, media, time), arc-swap, moka, memchr, sqlx, tokio, metrics, tracing. The `profile` crate depends on this one for the snapshot ([profile/](../profile/README.md)).
