# 0022. The public learning-circle routes are retired: they are not ported

- Status: Accepted (owner, 2026-12-17)
- Date: 2026-12-17
- Deciders: product owner

## Context

Wave 1 covers nine Django routes under `api/v1/public/` that serve learning circles:

| Route | State on `dev` |
|---|---|
| `GET public/lc-list` | 500 whenever the page is not empty |
| `GET public/{circle_id}/lc-details/` | always 500 |
| `GET public/lc-dashboard/` | always 500 |
| `GET public/lc-report/` and `lc-report/csv/` | 500 for authorised callers, 403 for others |
| `GET public/lc-enrollment/` and `lc-enrollment/csv/` | 500 for authorised callers, 403 for others |
| `GET public/college-wise-lc-report/` and its `csv/` | work |

Seven of them read model fields that no longer exist (W1-B1). None has a caller in the dashboard, the app, the Discord bot, the scheduler, the authserver or the media worker.

The dashboard's learning-circle pages use a different family, `api/v1/dashboard/learningcircle/…` (list, info, create, members, invites, meetings, reports; about 30 routes). Those are live and are ported in a later wave.

The owner said on 2026-12-17: "the lc routes are retired. learning-circle routes are the ones used by the dashboard".

## Decision

- The nine public routes above are not ported. Rust answers them with the JSON 404.
- nginx keeps `public/lc-*`, `public/{id}/lc-details/` and `public/college-wise-lc-report*` on Django until they are removed there.
- `dashboard/learningcircle/…` is not affected and will be ported like any other live module.
- The public filter lists `public/list/{country,state,district,college}/` are not part of this family, although their Django views are named `Lc…API`. They are location lists and are ported in wave 1.
- `public/global-count/` keeps its `learning_circle_count` field.
- W1-B1 is closed as "not ported".

## Consequences

- Wave 1 ports 49 routes and 76 operations instead of 58 and 85.
- The LC Reports capability is no longer needed by any wave 1 route.
- The routes still exist in Django. Someone has to remove them there, together with their serializers, once the production access logs show no traffic. The marketing site is outside the workspace and was not searched.

## Alternatives considered

- **Rebuild them on the current model.** No client calls them, and the dashboard already has its own learning-circle reports.
- **Port only the two working report routes.** They have no caller either.
