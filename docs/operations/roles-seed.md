# Seeding and switching the grant tables

The roles-as-data plan ([roles-as-data-plan.md](../architecture/roles-as-data-plan.md)) moves permission checks from the code table to the grant tables of alter 2.09 (`role_grant`, `user_grant`, `access_audit`). This runbook fills the tables, checks them, and moves the checks over one area at a time. How the tables decide is in [permissions.md](../modules/platform/permissions.md#the-grant-tables-permission_grantsrs-permission_sourcers-permission_seedrs).

## 1. Apply the alter

Alter 2.09 lives in `db-scripts` (branch `rust-migration`). It adds the role columns, the link expiry, and the three tables; it is safe to run twice. Nothing reads the new tables until step 4.

## 2. Look at the plan

```sh
mulearn-api roles seed --dry-run
```

It reads the database and prints what it would write, then writes nothing:

```text
roles to fill: 57 ({"access": 12, "label": 6, "system": 39}); links to scope: 5; role grants: 412; direct grants: 3
not granted: 4 rows of the Karma Voucher capability, which no rule reads (plan, D9)
dry run: nothing written
```

- **roles to fill**: roles without a `role_key`. Each gets a key from its title, a kind, a scope kind and a lock (system roles are locked).
- **links to scope**: unscoped links of `"{code} IGLead"` and the campus group-lead titles, given the interest group whose code is exactly `{code}`.
- **not granted**: capability rows of a type that no permission reads today. They grant nothing now, so the seed does not turn them into access; the count stays in the audit row.
- **no role titled ...**: a title the code names that the database lacks. Its grants are skipped; check whether the role was renamed.

## 3. Seed

```sh
mulearn-api roles seed
```

Everything is written in one transaction, with one `access_audit` row (`action = 'seed'`) holding the counts. The rows are stamped with `SYSTEM_ADMIN_ID` when that user exists. The command refuses when `role_grant` already has rows ("role_grant already holds N rows: the seed is a first fill"): a second run would bring back grants an Admin has since removed. A role or person deleted while it runs is skipped.

The command uses the same settings as the server (`MULEARN_RS_ENV_FILE`, the database variables). Run it once, on one machine, before any server reads the tables.

## 4. Compare, then shadow

```sh
mulearn-api roles check
```

It prints every difference, by role title, and exits non-zero when there is one:

```text
missing: Admins holds voucher.view (everywhere) in the code
direct grants: 0 missing, 0 extra
the grant tables differ from the code
```

`missing` is a grant the code gives that the table lacks (or scopes differently); `extra` is one only the table has. Right after the seed it prints "the grant tables equal the code". Later, differences are expected wherever an Admin has edited a role, so run it before switching an area, not as a health check.

Then run the servers with `MULEARN_RS_ACCESS_SOURCE=shadow`. The code still decides; each check also asks the tables, and a disagreement counts `mulearn_access_shadow_mismatches_total{permission="…"}` and logs `access shadow mismatch` with the user id and both answers. Watch the counter on `/metrics` for a few days of real traffic. It should stay at zero.

## 5. Switch, area by area

```sh
MULEARN_RS_ACCESS_SOURCE=grants
MULEARN_RS_ACCESS_GRANT_AREAS=voucher          # then voucher,location, …
```

The listed areas are decided by the tables and the rest by the code. When every area is listed, drop `MULEARN_RS_ACCESS_GRANT_AREAS` (unset means every area). A server refuses to start with an unknown area, or with areas and no `grants`.

**Rollback** is a restart with the previous setting: the code table is untouched, and the grant tables keep their rows.
