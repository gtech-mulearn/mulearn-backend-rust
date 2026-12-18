# 0032. IG leads can edit their own IG's community partners

- Status: Accepted (owner, 2026-12-17); amended by the migration team on 2026-12-19 (the at-least-one-IG rule below), awaiting the owner's confirmation
- Date: 2026-12-17
- Deciders: product owner

## Context

Community partners are shown on interest-group pages. A partner can be linked to several IGs (`ig_community_partner_link`). Reads are public. Writes (`POST`, `PATCH`, `DELETE` under `dashboard/community-partner/`) accept three role titles exactly: Admins, Associate and the platform-wide "IG Lead".

There are two kinds of IG lead:
- "IG Lead", platform-wide. The IG edit rule (`_can_manage_ig`) lets it manage every IG.
- "{code} IGLead", one per IG. It may manage only its own IG.

The dashboard edits partners inside the IG edit form (Manage IG), which it opens to per-IG leads. The backend refuses them, so their partner changes fail today (W1-B29).

The owner said: "corresponding ig leads should also have the option to edit".

## Decision

Permission `community_partner.write` ([ADR 0021](0021-permissions-named-in-code-roles-as-data-later.md)):

| Role | May write |
|---|---|
| Admins, Associate, "IG Lead" | any partner |
| "{code} IGLead" | a partner only if every IG it is linked to, before and after the change, is an IG they lead |

- This holds for create, edit and delete alike.
- The partner must also stay linked to at least one IG they lead. Otherwise a per-IG lead could create a partner with no IG, or clear a partner's IGs, leaving a partner only Admins can reach again. (Added by the migration team while building it, 2026-12-19.) So a per-IG lead cannot edit a partner linked to no IG, such as one an Admin made without groups; an Admin can.
- A partner shared with an IG the caller does not lead is refused with a 400 that says to ask an Admin.
- Roles are read from verified role links in the database, as everywhere.
- `{code} CampusIGLead` and `{code} CampusIGCoLead` (campus chapters of an IG) get no partner rights.

## Consequences

- Per-IG leads can manage their own IG's partners from the form they already see.
- A per-IG lead can never change what another IG's page shows.
- Parity classes the per-IG lead answers as INTENDED under W1-B29.

## Alternatives considered

- **Let a per-IG lead edit any partner linked to their IG.** A shared partner's name and logo would then change on another IG's page too.
- **No change.** Leaves the dashboard's partner editor failing for per-IG leads.
