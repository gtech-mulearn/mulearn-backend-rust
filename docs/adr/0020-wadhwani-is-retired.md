# 0020. The Wadhwani programme is retired: its routes are not ported

- Status: Accepted (owner, 2026-12-17)
- Date: 2026-12-17
- Deciders: product owner

## Context

The owner said on 2026-12-17: "wadhwani is no more used. so feel free to ditch it."

Wave 0 had ported the two Wadhwani boards:
- `GET leaderboard/wadhwani-college/`;
- `GET leaderboard/wadhwani-zonal/`.

They served programme karma on eight `#lp24-…`, `#ge-…` and `#cl-entrp-…` tasks, cached for 15 minutes, with one Django bug fixed (B17: duplicate memberships counted twice).

Django also has five integration routes under `api/v1/integrations/wadhwani/`: `auth-token/`, `user-login/`, `course-details/`, `course-enroll-status/` and `course-quiz-data/`. They call Wadhwani's servers with `WADHWANI_*` settings. The dashboard's Courses page (`src/features/courses/`) still calls three of them. The boards have no caller in the dashboard or the app.

## Decision

- The two boards are removed from Rust: `crates/leaderboard/src/wadhwani.rs`, their routes, their cache, their parity cases and their benchmark rows. Rust answers both paths with the JSON 404, and a test checks that.
- nginx keeps routing `leaderboard/wadhwani-*` and `integrations/wadhwani/*` to Django until those routes are removed from Django. No later wave ports them.
- B17 stays in the latent-bug list as "not ported".

## Consequences

- The leaderboard crate is smaller: one cache and one module fewer.
- The per-operation benchmark now covers 36 operations; its geometric-mean gain is ×30.7 (it was ×31.3 over 38, with the two Wadhwani boards at ×42 and ×46).
- Someone has to remove, outside this repository:
  - the Courses page's Wadhwani tab or calls in the dashboard;
  - the seven Django routes;
  - the `WADHWANI_*` settings and secrets.
- The seed script still creates the eight programme tasks, so seeded databases keep their contents and ids.

## Alternatives considered

- **Keep the ported boards** in case the programme returns. Code with no caller still has to be tested, benchmarked and reviewed in every wave.
- **Answer 410 Gone from Rust.** Django still serves these paths, and nginx decides where they go. A 404 from Rust only matters if nginx is misconfigured.
