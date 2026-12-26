#!/usr/bin/env python3
"""Repair the dangling references wave 4a reads in `mu_parity`, the source of the two parity copies.

`tools/seed.py` rewrites `user` with foreign key checks off, so rows of dev's other tables keep pointing at users it
removed; the companies some problem statements name are missing too. The foreign keys cascade, so real data cannot
hold such rows, and the servers then answer differently for a reason no deployment has (Django's inner joins drop the
rows from a page while its counts keep them). This script, idempotent and deterministic:

- maps every distinct missing user id of the tables below (sorted) onto the same number of existing users (sorted
  by id, highest first: the wave fixtures take learners from the low ids up), each a plain learner (no role other
  than Student/Mulearner, no company), active, not `system@mulearn`, and named by none of these columns, so no
  unique key can collide; one id keeps one replacement in every column;
- maps every distinct missing company id of `problem_statement.company_id` (sorted) onto the existing, not deleted
  companies, by id, in turn;
- deletes the meeting attendees whose meeting is missing (the cascade would have deleted them);
- changes no other column: the rows keep their `updated_at` (see `remap`);
- then checks that no dangling reference is left, and prints what it changed per column.

It writes to `mu_parity` only, through the `devclone.sh sql` path `paritylib.core.sql` uses. Run it after each
rebuild of `mu_parity`, before `scripts/parity_run.sh`:

    python3 tools/parity_seed_fix.py
"""

from __future__ import annotations

import sys

from paritylib.core import sql

DB = "mu_parity"
# The user columns of the tables the circle, project and problem statement routes read.
USER_COLUMNS = (
    ("learning_circle", "created_by"), ("learning_circle", "updated_by"),
    ("user_circle_link", "user_id"), ("user_circle_link", "invited_by"), ("user_circle_link", "assigned_by"),
    ("circle_meeting_log", "created_by"), ("circle_meeting_log", "updated_by"), ("circle_meet_attendees", "user_id"),
    ("projects", "created_by"), ("projects", "updated_by"),
    ("project_members", "user_id"), ("project_members", "created_by"),
    ("projects_votes", "user_id"), ("projects_votes", "created_by"), ("projects_votes", "updated_by"),
    ("projects_comments", "user_id"), ("projects_comments", "created_by"), ("projects_comments", "updated_by"),
    ("problem_statement", "created_by"), ("problem_statement", "updated_by"), ("problem_statement", "published_by"),
    ("problem_statement", "on_behalf_of"),
    ("problem_statement_interaction", "user_id"),
)
COMPANY_COLUMNS = (("problem_statement", "company_id"),)
ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"


def lit(v: str) -> str:
    return "'" + v.replace("\\", "\\\\").replace("'", "''") + "'"


def q(query: str) -> list[list[str]]:
    """A query on `mu_parity` only; values are written in as literals (no `%s` for core.sql to read)."""
    return sql(DB, query)


def columns() -> list[tuple[str, str]]:
    """USER_COLUMNS that exist in this copy (the schema follows dev)."""
    have = {(t, c) for t, c in q("SELECT TABLE_NAME, COLUMN_NAME FROM information_schema.COLUMNS "
                                  f"WHERE TABLE_SCHEMA = {lit(DB)}")}
    return [tc for tc in USER_COLUMNS if tc in have]


def dangling(table: str, column: str, target: str) -> str:
    return f"x.`{column}` IS NOT NULL AND NOT EXISTS (SELECT 1 FROM `{target}` t WHERE t.id = x.`{column}`)"


def missing_ids(cols, target: str) -> list[str]:
    ids: set[str] = set()
    for t, c in cols:
        ids |= {r[0] for r in q(f"SELECT DISTINCT x.`{c}` FROM `{t}` x WHERE {dangling(t, c, target)}")}
    return sorted(ids)


def counts(cols, target: str) -> dict[str, int]:
    return {f"{t}.{c}": int(q(f"SELECT COUNT(*) FROM `{t}` x WHERE {dangling(t, c, target)}")[0][0]) for t, c in cols}


def replacement_users(cols, n: int) -> list[str]:
    named = " AND ".join(f"NOT EXISTS (SELECT 1 FROM `{t}` x WHERE x.`{c}` = u.id)" for t, c in cols)
    rows = q(f"""SELECT u.id FROM `user` u WHERE {ACTIVE} AND u.muid <> 'system@mulearn'
                 AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                                 WHERE rl.user_id = u.id AND r.title NOT IN ('Student', 'Mulearner'))
                 AND NOT EXISTS (SELECT 1 FROM company c WHERE c.company_user_id = u.id)
                 AND {named} ORDER BY u.id DESC LIMIT {n}""")
    return [r[0] for r in rows]


def auto_updated(table: str) -> list[str]:
    """The table's `ON UPDATE CURRENT_TIMESTAMP` columns (`updated_at` of the statement tables)."""
    return [r[0] for r in q(f"""SELECT COLUMN_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = {lit(DB)}
                                AND TABLE_NAME = {lit(table)} AND EXTRA LIKE '%on update%' ORDER BY COLUMN_NAME""")]


def remap(cols, mapping: dict[str, str]) -> tuple[dict[str, int], list[str]]:
    """The rows each column holds of the old ids, and the UPDATEs that rewrite them to the new ones. Each UPDATE
    assigns the table's auto-updated columns to themselves, so the rows keep their times (an UPDATE that leaves
    them out stamps them with now, and the lists sorted by them would tie)."""
    changed: dict[str, int] = {}
    updates: list[str] = []
    if not mapping:
        return changed, updates
    olds = ", ".join(lit(o) for o in mapping)
    case = " ".join(f"WHEN {lit(o)} THEN {lit(n)}" for o, n in mapping.items())
    for t, c in cols:
        n = int(q(f"SELECT COUNT(*) FROM `{t}` WHERE `{c}` IN ({olds})")[0][0])
        if n:
            keep = "".join(f", `{a}` = `{a}`" for a in auto_updated(t) if a != c)
            updates.append(f"UPDATE `{t}` SET `{c}` = CASE `{c}` {case} END{keep} WHERE `{c}` IN ({olds})")
        changed[f"{t}.{c}"] = n
    return changed, updates


def apply(statements: list[str]) -> None:
    """All the changes in one transaction: a failure leaves the copy as it was."""
    if statements:
        q("START TRANSACTION; " + "; ".join(statements) + "; COMMIT")


def main() -> int:
    user_cols = columns()
    orphans = int(q("""SELECT COUNT(*) FROM circle_meet_attendees a
                       WHERE NOT EXISTS (SELECT 1 FROM circle_meeting_log m WHERE m.id = a.meet_id)""")[0][0])
    statements = ["""DELETE a FROM circle_meet_attendees a
                     WHERE NOT EXISTS (SELECT 1 FROM circle_meeting_log m WHERE m.id = a.meet_id)"""] if orphans else []

    # Companies first: MySQL checks a row's company key on any update of the row.
    companies = missing_ids(COMPANY_COLUMNS, "company")
    pool = [r[0] for r in q("SELECT id FROM company WHERE deleted_at IS NULL ORDER BY id")]
    if companies and not pool:
        print("mu_parity has no usable company; nothing changed", file=sys.stderr)
        return 1
    company_rows, company_sql = remap(COMPANY_COLUMNS, {old: pool[i % len(pool)] for i, old in enumerate(companies)})

    users = missing_ids(user_cols, "user")
    fresh = replacement_users(user_cols, len(users))
    if len(fresh) < len(users):
        print(f"only {len(fresh)} usable users for {len(users)} missing ones; nothing changed", file=sys.stderr)
        return 1
    user_rows, user_sql = remap(user_cols, dict(zip(users, fresh)))

    apply(statements + company_sql + user_sql)
    print(f"circle_meet_attendees rows of a missing meeting deleted: {orphans}")
    print(f"missing companies remapped: {len(companies)}; missing users remapped: {len(users)}")
    for col, n in {**company_rows, **user_rows}.items():
        if n:
            print(f"  {col}: {n} rows")

    left = {**counts(user_cols, "user"), **counts(COMPANY_COLUMNS, "company")}
    left = {k: v for k, v in left.items() if v}
    if left:
        print(f"dangling references left: {left}", file=sys.stderr)
        return 1
    print("no dangling reference left")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
