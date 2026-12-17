# 0011. The monthly student board counts approved karma only

- Status: Accepted (product owner, 2026-12-17: "yes it should only count approved")
- Date: 2026-12-17
- Deciders: product owner

## Context

On `dev`, `api/leaderboard/boards.py:37` builds the monthly student board from every karma log of the month, whatever its review state. Pending and rejected submissions rank students (latent bug B5). The monthly college board (`boards.py:68`) already filters `appraiser_approved=True`, and wallets only hold approved karma. So the two monthly boards disagreed.

## Decision

The monthly student board sums, per student, for the current UTC month `[first day 00:00, next month's first day 00:00)`:
- karma logs with `appraiser_approved = 1`;
- plus intern karma logs.

It keeps only positive totals, and ties end on the user id. A log with `appraiser_approved` NULL counts as not approved.

## Consequences

- When `students-monthly/` moves to Rust, some students drop in rank or leave the board. Those are the ones whose month was mostly pending or rejected submissions.
- The monthly student and college boards now agree with each other and with wallets.
- The parity rule `r_b5` recomputes both sums in SQL for every differing row and refolds the full board, so this difference is never confused with a regression.
- Django keeps the old behaviour until the route moves. Fixing `boards.py:37` in Django too would make the change land at once for everyone.

## Alternatives considered

- **Keep counting everything.** It rewards submissions that reviewers rejected.
- **Count pending but not rejected.** The board would jump when reviews land, and it would still disagree with the college board.
