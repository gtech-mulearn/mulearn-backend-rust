# 0026. Days and months stay in UTC, as Django computes them

- Status: Accepted (owner, 2026-12-17). Supersedes [ADR 0024](0024-day-and-month-boundaries-in-ist.md).
- Date: 2026-12-17
- Deciders: product owner

## Context

ADR 0024 recorded IST for the career lab day boundary, and the migration team extended it to calendar months. The owner then corrected the answer the same day: "i mistakenly said ist it should be utc". Nothing had been built on ADR 0024.

Django runs with `TIME_ZONE = "UTC"`. Every "today" and month boundary it computes is a UTC one:
- career lab: `lastdate >= today` (ongoing) and `lastdate < today` (previous), with today as the UTC date;
- the seven public calendars and the dashboard calendar: a month or a date range becomes UTC midnight to UTC midnight;
- the wave 0 monthly leaderboards: the current UTC month.

## Decision

- Career lab, calendars and monthly leaderboards keep Django's UTC boundaries. Rust computes "today" and month and day bounds in UTC.
- `platform::time` keeps its UTC helpers; no IST helpers are added.
- W1-B14 keeps its other two fixes: an `id` tiebreak and joins in place of two queries per row.
- The question of moving the monthly leaderboards to IST (raised under ADR 0024) is closed: they stay on UTC.

## Consequences

- No parity difference comes from time zones; these routes must MATCH Django on dates.
- The known effects stay, accepted by the owner:
  - a career lab posting stays "ongoing" until 05:30 IST on the day after its last day;
  - an event between 00:00 and 05:30 IST on the 1st of a month appears in the previous month's calendar.

## Alternatives considered

- **IST (ADR 0024).** Recorded by mistake and withdrawn by the owner.
