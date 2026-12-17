# 0030. One event visibility rule for every read

- Status: Accepted (owner, 2026-12-17)
- Date: 2026-12-17
- Deciders: product owner

## Context

Events have a scope: global, campus, ig, campus_ig or company. Today three reads apply three different rules (W1-B33; the security detail is in the confidential wave-1 blueprint):
- the public event list and featured events show global events only;
- the public event calendars show events of every scope;
- the dashboard calendar shows anonymous visitors global, company and every IG's events, and shows a logged-in user global, company, their IGs', their campus's and their campus IG's events.

The events module already has the rule the owner wants (`_build_scope_filter` in `api/dashboard/events/public_views.py`).

The owner said: "anon users see global events, logged in should see global + their scoped events like their ig events, their campus etc."

## Decision

One function, `events::visibility`, decides what a viewer may see. Every event read in wave 1 uses it: the public list, featured and detail routes, the public event calendars and the dashboard calendar.

| Scope | Anonymous | Logged in |
|---|---|---|
| global | shown | shown |
| campus | hidden | shown if the user has a verified membership of that college |
| ig | hidden | shown if the user is a member of that IG |
| campus_ig | hidden | shown if both of the above hold |
| company | hidden | shown if the user has a verified membership of that company |

- Routes that personalise read the login if there is one (`MaybeUser`); a request without a token is anonymous.
- An event the viewer may not see answers the detail route exactly as a missing event does.
- Status rules stay as they are per route (published, ongoing and completed are listed; deleted never).

## Consequences

- Anonymous visitors of the dashboard calendar and the public event calendars no longer see IG or company events (3 IG events on the dev clone).
- Logged-in users of the dashboard calendar no longer see other companies' events.
- Logged-in users of the public event list now also see their own scoped events.
- Later waves that read events (wave 4) use the same function.
- Parity classes the differences as INTENDED under W1-B33.

## Alternatives considered

- **Anonymous sees global and IG events everywhere.** Offered as an alternative; the owner chose global only.
