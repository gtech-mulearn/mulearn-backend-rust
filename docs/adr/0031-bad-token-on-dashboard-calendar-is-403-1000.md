# 0031. A bad token on the dashboard calendar gets the usual 403/1000

- Status: Accepted (owner, 2026-12-17: "your suggestion but keep ux in mind")
- Date: 2026-12-17
- Deciders: product owner, migration team

## Context

`dashboard/calendar/events/` works without a login, and personalises the answer for a logged-in user. When it gets a token it cannot accept, it answers 401 "Invalid or expired token." (W1-B11). Every other route answers 403 with `statusCode: 1000`, the signal to refresh.

Both clients already refresh on either answer:
- the dashboard (`src/api/client.ts`) treats a 401, a `statusCode` of 1000, or a message mentioning an invalid or expired token as "refresh and retry once"; if the refresh fails, it signs the user out;
- the app's interceptor refreshes once on any 401 or 403.

## Decision

- A request with a token that cannot be accepted gets the same refusal as every other route: 403, `statusCode: 1000`, and the same message text.
- A request without a token is anonymous and gets the anonymous calendar, as today.
- The token is not silently ignored: a user whose access token has expired is refreshed and sees their own calendar, rather than the anonymous one with their campus and IG events missing.

## Consequences

- For users nothing visible changes: the refresh happens in the background and the calendar loads once. Only a user whose refresh also fails is signed out, as on any other page.
- One refusal shape for every route, so neither client needs a special case.
- Parity classes the status difference as INTENDED under W1-B11.

## Alternatives considered

- **Keep 401.** Works with both clients today, but it is the only route that differs.
- **Treat a bad token as anonymous.** Never signs anyone out, but a logged-in user with an expired token silently gets the wrong calendar.
