# 0032. IG leads can edit their own IG's community partners

- Status: Accepted (owner, 2026-12-17); amended on 2026-12-19 (the at-least-one-IG rule below), proposed by the migration team and confirmed by the owner the same day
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

Permission `community_partner.write` ([ADR 0021](0021-permissions-named-in-code-roles-as-data-later.md); split into `community_partner.create`, `.edit` and `.delete` by step 2 of the [roles-as-data plan](../architecture/roles-as-data-plan.md), same holders):

| Role | May write |
|---|---|
| Admins, Associate, "IG Lead" | any partner |
| "{code} IGLead" | a partner only if every IG it is linked to, before and after the change, is an IG they lead |

- This holds for create and edit, and for deleting a partner wholly inside their IGs.
- **Delete of a shared partner (owner, 2026-12-19):** when a per-IG lead deletes a partner that is also linked to IGs they do not lead, it is taken off their own IGs only. The links to the IGs they lead are removed; the partner, its other links and its name and logo stay as they are. The answer is 200 "Community partner removed from your interest groups." The dashboard's Manage IG screen offers only "delete", and this lets a lead change what their own IG's page shows without touching another IG's page. Editing a shared partner's fields stays with Admins.
- The partner must also stay linked to at least one IG they lead. Otherwise a per-IG lead could create a partner with no IG, or clear a partner's IGs, leaving a partner only Admins can reach again. (Proposed by the migration team while building it and confirmed by the owner, 2026-12-19.) So a per-IG lead cannot edit a partner linked to no IG, such as one an Admin made without groups; an Admin can.
- An edit of a partner shared with an IG the caller does not lead, and a delete of a partner on none of their IGs, are refused with a 400 that says to ask an Admin.
- Roles are read from verified role links in the database, as everywhere.
- `{code} CampusIGLead` and `{code} CampusIGCoLead` (campus chapters of an IG) get no partner rights.

## Consequences

- Per-IG leads can manage their own IG's partners from the form they already see.
- A per-IG lead can never change what another IG's page shows, and can always take a partner off their own IG's page.
- Parity classes the per-IG lead answers as INTENDED under W1-B29, including the shared-partner delete (`cp:lead-unlink`).

## Alternatives considered

- **Let a per-IG lead edit any partner linked to their IG.** A shared partner's name and logo would then change on another IG's page too.
- **No change.** Leaves the dashboard's partner editor failing for per-IG leads.
