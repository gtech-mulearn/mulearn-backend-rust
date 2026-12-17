# 0024. Days and months that users see follow Indian time (wave 1)

- Status: Superseded by [ADR 0026](0026-days-and-months-stay-utc.md) on 2026-12-17. The owner corrected the answer the same day: UTC, not IST. Kept for the record; nothing was built on it.
- Date: 2026-12-17
- Deciders: product owner, migration team

## Context

Django runs with `TIME_ZONE = "UTC"`, so every "today" and every month boundary it computes is a UTC one. μLearn's users are in India (IST, UTC+05:30, no daylight saving).

- **Career lab (W1-B14).** `public/career-lab/ongoing/` lists postings with `lastdate >= today` and `previous/` those with `lastdate < today`, where today is the UTC date. From 00:00 to 05:30 IST the UTC date is still yesterday, so a posting whose last day has just ended in India stays "ongoing" until 05:30.
- **Calendars.** The seven public calendars take `month=YYYY-MM`, and the dashboard calendar takes `month` and `year` or `start_date` and `end_date`. All of them turn these into UTC bounds. An event at 01:00 IST on 1 December starts at 19:30 UTC on 30 November, so it appears in November's calendar and not in December's.

The owner chose IST for the career lab day boundary and left the calendar questions to the migration team ("choose wisely").

## Decision

- Career lab: "today" is the date in Asia/Kolkata.
- Calendars: a month, or a `start_date`/`end_date` range, means midnight to midnight in Asia/Kolkata, converted to UTC for the query. Stored values stay naive UTC, as Django writes them.
- `platform::time` gets IST helpers (today, month bounds, day bounds) with unit and property tests, so every later wave uses the same ones.
- This ADR covers wave 1 only. The wave 0 monthly leaderboards still use the UTC month, as Django does. Whether they move to IST too is an open question for the owner, because it changes which karma counts in which month.

## Consequences

- Career lab and calendar answers differ from Django between 00:00 and 05:30 IST and for events near a month boundary. Parity runs these routes with a frozen clock and classes the differences INTENDED under W1-B14 and W1-B9.
- One rule for both clients: the dashboard and the app see the same month.

## Alternatives considered

- **Keep UTC everywhere.** It matches Django, but it is wrong for every user for five and a half hours a day.
- **Let the client send its time zone.** Both clients are used in India only, and a parameter would be one more thing to validate and to get wrong.
