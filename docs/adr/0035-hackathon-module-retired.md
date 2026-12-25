# 0035. The hackathon module is retired: its routes are not ported

- Status: Accepted (owner, 2026-12-25)
- Date: 2026-12-25
- Deciders: product owner

## Context

Wave 4's discovery found that nothing calls `api/v1/hackathon/`: not the dashboard, the app, the Discord bot, the scheduler or the authserver. The dashboard has a route-access entry and a `hackathons:manage` key, but no page. Both clients run hackathons as events (`event_type` `hackathon`, [ADR 0030](0030-one-event-visibility-rule.md)).

The module mounts 18 paths and 42 operations. Every one of them requires the Admins role, applying included, so it cannot work as designed. 15 of the 42 always answer 500 to an Admin.

Asked on 2026-12-25 what to do with hackathon and muComics, the owner answered "need only the mucomics ported", and added that nothing should be left on Django.

## Decision

- Rust does not port the hackathon module. Every method on its paths answers the JSON 404, and a test (`retired::hackathon_routes_are_not_served`) checks all 18 paths.
- Unlike the Wadhwani routes ([ADR 0020](0020-wadhwani-is-retired.md)), nginx sends `hackathon/*` to Rust when wave 4 is cut over, so Django stops serving them too.
- The `hackathon*` tables and their rows stay. No data is deleted.
- The latent bugs found in the module (`W4-HCK-1` to `W4-HCK-21`) are listed as "not ported".

## Consequences

- 42 operations fewer to port, test, benchmark and review.
- Someone has to remove, outside this repository: the dashboard's route-access entry and `hackathons:manage` key, and the Django module.
- If hackathons as a separate product come back, they start from the events module, which already carries the hackathon event type.

## Alternatives considered

- **Port the module with its bugs fixed.** Nothing would call it.
- **Keep it on Django.** The owner asked that nothing stay on Django.
