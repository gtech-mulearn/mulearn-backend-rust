# 0033. Private profiles: boards keep names; the user lookup treats private as missing

- Status: Accepted (owner, 2026-12-17)
- Date: 2026-12-17
- Deciders: product owner

## Context

A user's profile is private unless they turn on "Public Profile" (`user_settings.is_public`). Private is the default: 298 of 301 users on the dev clone. The dashboard promises: "Others won't be able to view your profile until you make it public."

Public reads treat private users differently (W1-B34; the security detail is in the confidential wave-1 blueprint):
- leaderboards (wave 0), campus top learners and the Beken list show every user's name and picture;
- `public/profile-pic/` returns any user's picture;
- `public/external/user/` answers differently for a μID that does not exist and for one whose profile is private.

## Decision

- `public/external/user/` answers a private profile exactly as a missing one: 404, "User not found".
- Boards, campus top learners, the Beken list and `public/profile-pic/` keep showing names and pictures. Hiding private users would empty them, and the promise covers the profile page only.

## Consequences

- No public read can tell whether a μID exists but is private.
- If boards should ever honour privacy, the default has to change first; that is a product decision of its own.
- Parity classes the external lookup's private answers as INTENDED under W1-B34.

## Alternatives considered

- **Hide private users everywhere public.** Empties every board while private is the default.
- **Hide only their pictures.** Leaves names, so it protects little, and boards would look broken.
