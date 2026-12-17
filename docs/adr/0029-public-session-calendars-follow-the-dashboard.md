# 0029. Public session calendars follow the dashboard calendar's rule

- Status: Accepted (owner, 2026-12-17)
- Date: 2026-12-17
- Deciders: product owner

## Context

The public session calendars (`calendar/ig-mentor/{id}/sessions/`, the campus and company session calendars) list sessions in every status, and put every past session that is not COMPLETED under "ongoing", a cancelled one included (W1-B8). Sessions have six statuses: REQUESTED, PENDING_APPROVAL, SCHEDULED, COMPLETED, CANCELLED, REJECTED. On the dev clone, 7 of 12 sessions are requested, pending or rejected.

The dashboard calendar (`dashboard/calendar/events/`) already has a rule:
- upcoming: SCHEDULED and starting later;
- ongoing: SCHEDULED and already started;
- completed: COMPLETED, CANCELLED or REJECTED;
- REQUESTED and PENDING_APPROVAL are not shown.

The owner said: "follow dashboard".

## Decision

- The public session calendars use the dashboard calendar's status and bucket rule exactly, from one function in the `calendar` crate that both use.
- A `status` filter for a hidden status (REQUESTED, PENDING_APPROVAL) returns no sessions.
- The dashboard calendar's cap of 100 rows per bucket is not copied to the public calendars: they have no cap ([ADR 0025](0025-calendars-no-default-window-strict-month.md)).
- Order is `starts_at, id`.

## Consequences

- Requests between mentees and mentors are no longer public.
- As on the dashboard, a SCHEDULED session that is never marked completed stays under "ongoing". Nothing marks sessions completed automatically today.
- Parity classes the differences as INTENDED under W1-B8.

## Alternatives considered

- **SCHEDULED and COMPLETED only, with "ongoing" ending at `ends_at`.** Suggested in the plan; the owner chose one rule for both calendars.
