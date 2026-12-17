# 0028. A college change waits for the campus to approve it

- Status: Accepted (owner, 2026-12-17)
- Date: 2026-12-17
- Deciders: product owner

## Context

`PATCH dashboard/college/change-college/` lets a logged-in user move their college membership, or add one, and change their department. Both the dashboard and the app call it. Today the moved or new membership is marked verified at once (W1-B28; the security detail is in the confidential wave-1 blueprint).

The code's own comment gives the reason: "there is no manual campus-transfer approval flow". That was true when it was written (2026-07-21). Since 2026-09-14 there is one:
- `GET/PATCH dashboard/user/unverified-org-links/` lists unverified college memberships and lets an Admin, or the Campus Lead of that college, verify them;
- the dashboard shows it on the Campus Manage page ("unverified members").

The campus helper (`get_user_college_link`) already says a pending college transfer should not override an established verified membership.

The owner accepted the recommendation on 2026-12-17.

## Decision

- **Moving to another college:** the membership moves to the new college as unverified. The department is updated as requested. Membership of the old college ends at once.
- **Adding a first college:** the new membership is unverified.
- **Changing only the department** (same college): the verified state does not change.
- **Approval** uses the existing queue: the new college's Campus Lead or an Admin verifies the membership.
- **Campus role holders are refused.** A user with a verified Campus Lead, Lead Enabler or Enabler role (the campus staff of `campus_staff_required`), or a `{code} CampusIGLead` or `{code} CampusIGCoLead` role, cannot change college here, because that role belongs to their current college. The answer is a 400 that says to ask an Admin.
- **The answer keeps Django's fields** (`org_id`, `org_title`, `department_id`, `department_title`, `action`) and adds `verified: false`, so a client can show "pending". The message says the change waits for the campus to approve it.
- The user row is locked for the whole change, as planned.
- In later waves, campus roles act only on the verified college membership. The helper's fallback to an unverified link is not ported.

## Consequences

- The user's profile shows the new college at once: the profile reads the membership whether or not it is verified.
- Until approval, the user is not counted in the new college's verified members and does not see its campus-scoped events ([ADR 0030](0030-one-event-visibility-rule.md)).
- Campus Leads get work in a queue that already exists.
- Signup still marks the college it is given as verified. That is a later wave's decision.
- Parity classes these answers as INTENDED under W1-B28.

## Alternatives considered

- **Keep the old verified membership until the new one is approved.** Better for the user, but approval runs in a Django route outside wave 1, which would then also have to remove the old membership.
- **Keep auto-verification.** Its stated reason no longer holds.
