# 0012. Account deletion becomes a soft delete

- Status: Accepted (product owner, 2026-12-17: "soft delete")
- Date: 2026-12-17
- Deciders: product owner

## Context

`DELETE /api/v1/dashboard/profile/` (`api/dashboard/profile/profile_view.py:124-133`) calls `User.objects.get(id=...).delete()`. Django's collector then walks 299 foreign-key fields to `User`:

| `on_delete` | Fields |
|---|---|
| CASCADE | 107 |
| `SET(SYSTEM_ADMIN_ID)` | 145 |
| SET_NULL | 38 |
| DO_NOTHING | 8 |
| RESTRICT | 1 |

The database itself has 329 foreign-key constraints to `user`. The hard delete has four problems:

- **It erases other people's data.** Authorship columns such as `achievement.created_by`, `projects.created_by` and `company.company_user` cascade. Deleting an admin deletes the achievements they created and every student's log rows for those achievements.
- **It rewrites history.** 145 `created_by` and `updated_by` columns move to the system admin.
- **It can fail half-way.** A RESTRICT on `events_log.edited_by`, the DO_NOTHING fields and 52 NO ACTION constraints on tables Django does not map can make it raise. The request then answers 500.
- **It has a known security defect, B11.**

No first-party client calls the route. The dashboard and the app both send people to support. The UI text promises that deletion is permanent.

The `user` table already has the columns a soft delete needs:
- `suspended_at` and `suspended_by`, which every read path, login and token check already honours;
- `deleted_at` and `deleted_by`, which are unused. They come from alter-1.29 and are not mapped in Django.

## Decision

When Rust ports `DELETE ""` (wave 2), it is a soft delete. It never runs a SQL `DELETE` on `user`.

**At request time, in one transaction:**

1. Require re-authentication: the current password, or an OTP for accounts without a password. This closes B11.
2. Set `suspended_at = now()` and `suspended_by = <self>`. Every existing hide, login refusal and token refusal then applies within the 60 s account-state cache (ADR 0005).
3. Set `deleted_at = now()` and `deleted_by = <self>`. This tells a self-deletion apart from an admin suspension, and starts the grace clock.
   - Both columns always point at the user themself. Their database foreign keys are `ON DELETE CASCADE`, so pointing them at another account would tie this row's life to that account.
4. Set `user_settings.is_public = 0`.
5. Set `discord_id = NULL`. This frees the unique id and stops the Discord bot treating the person as a member.
6. Delete the user's `user_push_device` rows.
7. Hide the user's images: quarantine the disk files and detach any R2 attachments (ADR 0015).

After commit, revoke the user's authserver sessions.

**A daily purge job** handles accounts where `deleted_at` is older than 30 days and `suspended_by = id`. It anonymises the `user` row:
- `full_name = 'Deleted user'`;
- a tombstone email (`deleted-<id>@deleted.invalid`) and muid, so the old ones can be reused;
- NULL for phone, date of birth, gender, password, district and verification fields.

It deletes the purely personal rows: socials, domains, end goals, push preferences, devices, integration authorisations, password-reset rows, notifications and image files. Karma, wallet and other activity rows stay, now de-identified, so college totals and task statistics do not change.

**Restore** is a support action, only during the grace period. It clears `suspended_*` and `deleted_*` and brings the images back. The profile comes back private, without the Discord link and without push devices.

No schema change is needed (ADR 0007). Django only has to map the two `deleted_*` columns if it runs the purge job.

## Consequences

- Deleting an account no longer deletes other people's data or rewrites audit columns. It cannot fail half-way.
- The UI promise "permanent" holds after the 30-day purge, not immediately. The dashboard and app copy should name the grace period. Legal must confirm the period and any duties to keep data, including for users under 18.
- These must be fixed before launch, or the deleted person stays visible somewhere:
  - **B13**, so a new sign-up with the same email gets a clear 400, not a 500;
  - Django's karma feed, which shows last month's top user without checking suspension (Rust's feed already checks);
  - the 36 lists reached through link tables that do not check suspension;
  - the Discord bot, which reads `user` directly;
  - the production token checks listed in the confidential blueprint.
- Free text the person wrote (project posts, comments) needs a policy decision: delete it in the purge, or keep it shown as "Deleted user".
- Backups and database dumps, including local clones, keep personal data after a purge. They need a retention period.

## Alternatives considered

- **Keep the hard delete and add re-authentication.** This fixes B11 but keeps the cross-user cascade, the rewritten audit columns and the half-way failures.
- **Soft delete without a purge.** This breaks the "permanent" promise and would not satisfy an erasure request.
- **A new `account_deletion` table.** It is cleaner, but it is a schema change, and the existing columns are enough.
