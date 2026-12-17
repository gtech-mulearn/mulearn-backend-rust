# 0025. Calendars: no default window, and a malformed month is an error

- Status: Accepted. No default window: owner, 2026-12-17. The rest: chosen by the migration team under the owner's delegation. Amended 2026-12-17: month bounds stay UTC ([ADR 0026](0026-days-and-months-stay-utc.md)).
- Date: 2026-12-17
- Deciders: product owner, migration team

## Context

The seven public calendars (`api/v1/calendar/…`: IG, campus and company sessions and events, the event calendar) take an optional `month=YYYY-MM` (W1-B9):

- Without `month`, they return the entity's whole history. On the 50k-user bench database that is 510 sessions for one company, in 15 ms of SQL.
- Django's `_parse_month` turns any value it cannot read into "no month". So `?month=2026-13` or `?month=December` silently returns the whole history.
- Rows with the same start time have no tiebreak, so their order can change between calls.

The dashboard calendar (`dashboard/calendar/events/`), the only calendar with callers (the dashboard and the app), is different. It already requires `month` and `year` or a date range of at most 93 days, and it answers 400 "Invalid month provided." for a bad month.

Asked whether calendars without `month` should get a default window or a cap, the owner said: "no i think. choose wisely".

## Decision

- **No default window and no cap.** A call without `month` keeps returning the whole history, as it does today. A cap would silently drop rows, and a window would change what existing callers get.
- **The cost stays bounded without changing answers.** Each public calendar answer is cached per entity and month for 60 s (the staleness accepted in ADR 0016), built once even when many requests arrive together (`cache::Flight`). The per-client throttle applies. The sessions' participants are loaded with one query, not one per session.
- **A malformed month is a 400.** `month` must be `YYYY-MM` or `YYYY-M`, with a month from 1 to 12. Anything else answers the failure envelope with "Invalid month provided.", the dashboard calendar's own message. An empty `month=` still means "no month", as in Django. A caller that sends a month wants that month, never the whole history.
- **Stable order:** `ORDER BY starts_at, id`.
- Month bounds stay UTC, as in Django ([ADR 0026](0026-days-and-months-stay-utc.md)).

## Consequences

- No existing valid call changes, apart from the tiebreak.
- A caller that sends a bad month now gets an error and not the whole history. None of the seven public calendars has a caller in the workspace. The marketing site was not searched, so the production access logs should be checked for `month` values before cutover.
- Parity classes the malformed-month answers as INTENDED under W1-B9.

## Alternatives considered

- **Default to the current month.** Rejected by the owner, and it would change the answer for every caller that omits `month`.
- **A hard row cap or pagination.** The cap silently truncates; pagination changes the response shape for every caller.
- **Keep ignoring a malformed month.** It hides caller bugs and turns a cheap request into the most expensive one.
