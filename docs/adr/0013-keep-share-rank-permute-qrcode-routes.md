# 0013. Keep the share-profile, rank, permute and QR routes; port them with fixes later

- Status: Accepted (product owner, 2026-12-17: "no, keep it for now")
- Amended 2026-12-25: ported in wave 4d (owner). The six operations are served by `crates/profile` (`share.rs`, `card.rs`) as the Decision below plans them; see [modules/profile](../modules/profile/README.md#sharing-cards-and-terms-wave-4d).
- Date: 2026-12-17
- Deciders: product owner

## Context

The first blueprint proposed retiring six operations under `/api/v1/dashboard/profile/` that no first-party client calls. Their known defects are B9 and B10:

| Route | Django view | Today |
|---|---|---|
| `GET share-user-profile/` | `ShareUserProfileAPI.get` | Login. Every call answers 500: the method returns nothing when there is no uuid. |
| `GET share-user-profile/<uuid>/` | same | Login. B9. |
| `PUT share-user-profile/<uuid>/` | `ShareUserProfileAPI.put` | Every call answers 500: the method does not accept the uuid argument. |
| `GET rank/<muid>/` | `UserRankAPI` | Public. B10. A user without a wallet gets a 500. |
| `GET permute/<muid>/` | `UserPermuteAPI` | Public. B10. Picks the college in no fixed order. |
| `GET qrcode-get/<uuid>/` | `QrcodeRetrieveAPI` | Public. Despite its name, it answers only `{"profile_pic": url}`. |

The working privacy toggle, `PUT share-user-profile/`, is a different route. Rust already serves it.

Callers, checked in every branch of the dashboard, the app, the Discord bot, the scheduler, the authserver and the OIDC test app:
- None of these call any of the six.
- The bot links to `/embed/rank/<muid>`, a different route that exists in no backend branch.
- Callers outside these repositories, such as the marketing site or partners, cannot be ruled out from source code.

## Decision

- Keep all six on Django for now. Nginx keeps sending them there.
- Port them in a late wave, after the production access logs show who calls them. When ported, each becomes a pure read with the problems fixed:
  - **`GET share-user-profile/`:** answers the caller's `{"is_public", "profile_url"}`. No files, no network calls.
  - **`GET share-user-profile/<uuid>/`:** for the caller or a public, active profile, the same JSON, or a QR PNG rendered in memory that encodes the muid profile URL. It never writes files and never fetches remote assets. A missing settings row means private.
  - **`PUT share-user-profile/<uuid>/`:** reuses the privacy toggle when the uuid is the caller, and answers 403 otherwise.
  - **`rank/<muid>/`:** keeps its response shape. It lists verified roles and active learner interest groups only, applies the same `is_public` and suspension rules as the other muid routes, and takes rank and karma from the leaderboard snapshot. A missing wallet means karma 0 and no rank.
  - **`permute/<muid>/`:** applies `is_public` and suspension, and picks the college by `created_at` then `id`. If a partner turns out to need it, it moves behind the integration key.
  - **`qrcode-get/<uuid>/`:** keeps `{"profile_pic"}` and reads the URL from the media store (ADR 0015). An unknown uuid gives a stable "not found" message.
- These fixes are logged as latent bugs and classed INTENDED in parity (ADR 0003).

## Consequences

- Wave 0 is unaffected: the six stay off the Rust router.
- Until they move, two of the six keep answering 500 and B9 and B10 stay open on Django. The kept routes carry that cost.
- Before the port, someone with production access runs the access-log check for these five paths.

## Alternatives considered

- **Retire them now.** This was the blueprint's proposal. The owner prefers to keep them until callers outside the repositories are ruled out.
- **Port them as they are.** That would copy the defects (ADR 0003 forbids it).
