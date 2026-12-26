# Documentation and decisions

Docs change in the same commit as the code they describe. A reader should never need the code to learn what a route does or who may call it.

## Where things go

| What | Where |
|---|---|
| What a crate serves: routes, rules, roles, data, differences from Django, tests | `docs/modules/<crate>/README.md` (more pages beside it when it is large) |
| A decision others must follow, with its reasons | `docs/adr/NNNN-title.md`, listed in [adr/README.md](../adr/README.md) |
| Who holds which role, and what each role reaches | `docs/roles/`; the permission table is [permission-matrix.md](../roles/permission-matrix.md) |
| How the system fits together; settings | `docs/architecture/` |
| How to run, test, compare, benchmark, build, cut over | `docs/operations/` |
| How we write code | `docs/engineering/` (this folder) |
| The record of each migration wave | `docs/slices/` |
| Measured performance | `docs/performance/` |
| In-code facts (a function's contract, a crate's route table) | `//!` and `///` comments, with runnable examples |

## A module page

Follow the shape of `docs/modules/vouchers/README.md`:
1. **Title and one paragraph**: what the crate serves and what Django code it replaces.
2. **Routes**: a table of route (relative to `/api/v1/`), methods, access and the code that serves it.
3. **Behaviour**: the rules, grouped by feature, with latent-bug ids in brackets.
4. **Roles**: who may do what, with links to `docs/roles/`.
5. **Data**: the tables read and written, and anything kept in Redis.
6. **Differences from Django**: a table with one row per id: what Django did, what Rust does. Older pages call this section "Changes from Django"; search for both.
7. **Tests**: where the tests are and what they cover.

## Decisions

Write an ADR when a choice changes a rule other code or other people rely on: a new pattern, an exception to one, an owner's ruling, a behaviour that differs from Django on purpose across modules. The template is the existing records: Status, Date, Deciders, Context, Decision, Consequences, Alternatives considered.

- Number records in sequence; never reuse a number.
- An accepted record is not edited, except its Status line. A later decision supersedes it, and both records say so: the old one's Status becomes `Superseded by NNNN` (see 0024 and 0026).
- An owner's ruling says so in its status: `Accepted (owner, 2026-12-17)`.

## Ids for fixed defects

A Django defect fixed in Rust gets an id when it is found, used in the code comment, the module page's differences table and the parity INTENDED entry. The migration waves used `W<wave>-<area>-<n>` (for example `W5-KV-2`); continue the module's existing sequence when you fix another defect in the same area.

## Security findings

Some fixed defects are security flaws that may still be open in Django. Public docs, code comments, test names and commit messages name them **only by id**, and may state the rule Rust enforces; they never describe how to exploit the flaw. Details stay in confidential notes outside the repository.

These files hold such details and are never committed (the `.gitignore` keeps them out; do not force-add them): `BLUEPRINT*.md`, `waves/*/confidential/`, `*.confidential.md`, `migration_telemetry.json`, `migration_infographic.html`. Never commit `.env` files, keys, credentials or parity dumps (`bench/results/parity*.json`).

## Style

- Plain English, short sentences, present tense. Say what the code does, not what it "should" do.
- Write routes relative to `/api/v1/` (`dashboard/karma-voucher/create/`).
- Refer to Django as `file.py:line` on the baseline commit the module page names.
- Use tables for routes, roles and differences; use numbered steps for procedures.
- Name numbers with their unit and where they were measured (`×8.1 against Django, wave 5a workload, PGO build, 2026-12-26`).
