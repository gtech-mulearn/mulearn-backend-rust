#!/usr/bin/env python3
"""Layer the seeded world onto the dev clone, keeping every dev row: the end-to-end test database.

    tools/merge_seed.py --stage mu_test_e2e_stage --target mu_test_e2e

seed.py and seed_w1.py build their world by emptying the tables they own and writing synthetic rows,
which suits parity and benchmarks but throws away the real rows of a dev clone. An end-to-end run
wants both: the dev clone's own users, organisations, tasks and settings, and enough synthetic users,
karma, events, circles, jobs and mentors that every operation has data to work on.

So the seeders write into a throwaway copy (the stage), and this tool merges the stage's rows of
those tables into the target:

  * A stage row that matches a target row on a unique key (role title, interest group name or code,
    organisation code, task hashtag, user email...) or on a natural key (NATURAL: a level's order, a
    district's name in its zone, a user's settings row) is the same thing: it is dropped, and every
    stage row that pointed at it is pointed at the target's row instead. Roles are looked up by
    title in the code, so a second "Campus Lead" would break permissions; this is why they merge.
  * Every other stage row is inserted as it is (UUID keys never collide); a table with an integer key
    is shifted past the target's largest id first.

Tables are handled parents first (by their foreign keys), so a child's references are already
rewritten when its own keys are compared. Bookkeeping references (created_by, verified_by, ...: a
column ending in _by or _by_id) would make cycles (a district's creator is a user, a user's district
is a district); they play no part in identity, so they are left out of the order and rewritten in the
target's new rows at the end. Foreign keys to tables outside the seeded set (event tags,
affiliations, intern teams) are left alone: the stage is a copy of the target, so they hold.
Only mu_test*/mu_parity* databases are accepted, and the target's existing rows are never changed.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from paritylib.core import DEVCLONE, sql  # noqa: E402
import seed  # noqa: E402
from seed_w1lib import constants as w1  # noqa: E402

# Keys that say two rows are the same thing where the schema has no unique index for it. NULLs
# compare equal here (<=>): a level with no level system matches the target's level of that order.
NATURAL = {
    "country": ("name",), "state": ("name", "country_id"), "zone": ("name", "state_id"),
    "district": ("name", "zone_id"), "department": ("title",), "task_type": ("title",),
    "level": ("level_order", "level_system_id"), "college": ("org_id",), "user_settings": ("user_id",),
    "user_mentor": ("user_id",), "community_partner": ("name",), "categories": ("name", "entity_type", "entity_id"),
}
INTEGER = {"tinyint", "smallint", "mediumint", "int", "bigint"}
SAFE_DB = re.compile(r"^mu_(test|parity)[a-z0-9_]*$")


def seeded_tables() -> list[str]:
    """Every table seed.py or seed_w1.py writes, sorted.

    >>> {"user", "role", "learning_circle", "system_setting"} <= set(seeded_tables())
    True
    """
    return sorted(set(seed.TABLES) | set(w1.TABLES) | set(w1.ADDED) | {"system_setting"})


@dataclass
class Table:
    """What the merge needs to know about one table."""

    name: str
    pk: str
    pk_type: str
    columns: list[str]
    unique: dict[str, tuple[str, ...]] = field(default_factory=dict)  # index name -> columns
    fks: dict[str, str] = field(default_factory=dict)  # column -> referenced table


def bookkeeping(column: str) -> bool:
    """Whether a reference only records who did something (rewritten last, never ordered on).

    >>> [bookkeeping(c) for c in ("created_by", "created_by_id", "verified_by", "user_id", "district_id")]
    [True, True, True, False, False]
    """
    return column.endswith(("_by", "_by_id"))


def order(tables: dict[str, Table]) -> list[str]:
    """Parents before children; self references, bookkeeping references and outside tables are ignored.

    >>> t = lambda n, **fks: Table(n, "id", "char", ["id"], fks=fks)
    >>> order({"link": t("link", user_id="user", role_id="role"), "role": t("role", created_by="user"),
    ...        "user": t("user", district_id="district", referrer_id="user"),
    ...        "district": t("district", created_by="user")})
    ['district', 'role', 'user', 'link']
    """
    deps = {n: {p for c, p in t.fks.items() if p in tables and p != n and not bookkeeping(c)}
            for n, t in tables.items()}
    done: list[str] = []
    while deps:
        ready = sorted(n for n, d in deps.items() if d <= set(done))
        if not ready:
            raise SystemExit(f"foreign keys form a cycle among: {sorted(deps)}")
        done += ready
        for n in ready:
            del deps[n]
    return done


def q(name: str) -> str:
    """A quoted identifier.

    >>> q("key")
    '`key`'
    """
    return f"`{name}`"


def statements(t: Table, stage: str, target: str, natural: tuple[str, ...] = ()) -> list[str]:
    """The SQL that merges one stage table into the target, run after its parents were merged.

    >>> sql_ = statements(Table("role", "id", "char(36)", ["id", "title"], {"title": ("title",)}), "st", "tg")
    >>> [x.split(" ")[0] for x in sql_]
    ['DROP', 'CREATE', 'ALTER', 'INSERT', 'INSERT', 'DELETE', 'INSERT']
    >>> "y.`title` = x.`title`" in sql_[3] or "x.`title` = y.`title`" in sql_[3]
    True
    """
    s, tg, pk = f"{q(stage)}.{q(t.name)}", f"{q(target)}.{q(t.name)}", q(t.pk)
    m = f"{q(stage)}.{q('_merge_' + t.name)}"
    out = [f"DROP TABLE IF EXISTS {m}",
           f"CREATE TABLE {m} (old {t.pk_type} PRIMARY KEY, new {t.pk_type} NOT NULL, kept TINYINT NOT NULL)"]
    if t.unique:
        # The stage's unique indexes become plain ones: rewriting references below may make two stage rows
        # equal on a key for a moment (two seeded groups that are one group in the target).
        out.append(f"ALTER TABLE {s} " + ", ".join(
            f"DROP INDEX {q(n)}, ADD INDEX {q(n)} ({', '.join(q(c) for c in cols)})" for n, cols in sorted(t.unique.items())))
    for col, parent in sorted(t.fks.items()):
        if parent != t.name and not bookkeeping(col):
            out.append(f"UPDATE {s} x JOIN {q(stage)}.{q('_merge_' + parent)} p ON x.{q(col)} = p.old "
                       f"SET x.{q(col)} = p.new")
    keys = [(cols, "=") for _, cols in sorted(t.unique.items())] + ([(natural, "<=>")] if natural else [])
    for cols, op in keys:
        on = " AND ".join(f"x.{q(c)} {op} y.{q(c)}" for c in cols)
        out.append(f"INSERT IGNORE INTO {m} SELECT x.{pk}, y.{pk}, 0 FROM {s} x JOIN {tg} y ON {on} "
                   f"WHERE x.{pk} <> y.{pk}")
    for cols, op in keys:
        # Stage rows equal on a key among themselves (and not the target's) become one: the smallest key of the
        # group, which no other row of the group can map away.
        on = " AND ".join(f"x.{q(c)} {op} y.{q(c)}" for c in cols)
        out.append(f"INSERT IGNORE INTO {m} SELECT x.{pk}, MIN(y.{pk}), 0 FROM {s} x JOIN {s} y ON {on} "
                   f"AND y.{pk} < x.{pk} WHERE x.{pk} NOT IN (SELECT old FROM {m}) GROUP BY x.{pk}")
    out.append(f"DELETE x FROM {s} x JOIN {m} p ON x.{pk} = p.old")
    if t.pk_type.split("(")[0] in INTEGER:
        # One shift for every row keeps them distinct; ORDER BY DESC keeps the update itself collision-free.
        out += [f"SET @shift = (SELECT COALESCE(MAX({pk}), 0) FROM {tg})",
                f"INSERT INTO {m} SELECT {pk}, {pk} + @shift, 1 FROM {s}",
                f"UPDATE {s} SET {pk} = {pk} + @shift ORDER BY {pk} DESC"]
    for col, parent in sorted(t.fks.items()):
        if parent == t.name and not bookkeeping(col):
            out.append(f"UPDATE {s} x JOIN {m} p ON x.{q(col)} = p.old SET x.{q(col)} = p.new")
    cols = ", ".join(q(c) for c in t.columns)
    out.append(f"INSERT INTO {tg} ({cols}) SELECT {cols} FROM {s} x "
               f"WHERE NOT EXISTS (SELECT 1 FROM {tg} y WHERE y.{pk} = x.{pk})")
    return out


def bookkeeping_statements(tables: dict[str, Table], stage: str, target: str) -> list[str]:
    """The last pass: bookkeeping references in the target's new rows pointed at merged rows.

    Only rows this merge inserted can hold a stage key that was merged away (dev rows never saw them).

    >>> t = {"zone": Table("zone", "id", "char(36)", ["id"], fks={"created_by": "user", "state_id": "state"})}
    >>> bookkeeping_statements(t, "st", "tg")
    ['UPDATE `tg`.`zone` x JOIN `st`.`_merge_user` p ON x.`created_by` = p.old SET x.`created_by` = p.new']
    """
    return [f"UPDATE {q(target)}.{q(n)} x JOIN {q(stage)}.{q('_merge_' + p)} p ON x.{q(c)} = p.old SET x.{q(c)} = p.new"
            for n, t in sorted(tables.items()) for c, p in sorted(t.fks.items()) if bookkeeping(c)]


def describe(db: str, names: list[str]) -> dict[str, Table]:
    """Keys, columns and foreign keys of the named tables, from information_schema."""
    inlist = ",".join(f"'{n}'" for n in names)
    where = f"table_schema = '{db}' AND table_name IN ({inlist})"
    tables: dict[str, Table] = {}
    for name, col, ctype in sql(db, "SELECT c.table_name, c.column_name, c.column_type FROM information_schema.columns c "
                                    "JOIN information_schema.key_column_usage k USING (table_schema, table_name, column_name) "
                                    f"WHERE c.table_schema = '{db}' AND c.table_name IN ({inlist}) AND k.constraint_name = 'PRIMARY'"):
        tables[name] = Table(name, col, ctype, [])
    for name, col in sql(db, f"SELECT table_name, column_name FROM information_schema.columns WHERE {where} "
                             "AND extra NOT LIKE '%GENERATED%' ORDER BY table_name, ordinal_position"):
        if name in tables:
            tables[name].columns.append(col)
    for name, index, cols in sql(db, "SELECT table_name, index_name, GROUP_CONCAT(column_name ORDER BY seq_in_index) "
                                     f"FROM information_schema.statistics WHERE {where} AND non_unique = 0 "
                                     "AND index_name <> 'PRIMARY' GROUP BY table_name, index_name"):
        if name in tables:
            tables[name].unique[index] = tuple(cols.split(","))
    for name, col, ref in sql(db, "SELECT table_name, column_name, referenced_table_name FROM information_schema.key_column_usage "
                                  f"WHERE {where} AND referenced_table_name IS NOT NULL"):
        if name in tables and ref in names:
            tables[name].fks[col] = ref
    missing = sorted(set(names) - set(tables))
    if missing:
        raise SystemExit(f"{db} has no primary key for: {missing}")
    return tables


def run(db: str, script: str) -> str:
    """Run a SQL script on a local test database through the container's mysql client."""
    return subprocess.run(["bash", str(DEVCLONE), "sql", db, "--default-character-set=utf8mb4", "-N"],
                          input=script, check=True, capture_output=True, text=True).stdout


def count(db: str, table: str) -> int:
    return int(sql(db, f"SELECT COUNT(*) FROM {q(db)}.{q(table)}")[0][0])


def merge(stage: str, target: str, names: list[str] | None = None) -> list[tuple[str, int, int, int]]:
    """Merge the seeded tables (or `names`); returns (table, stage rows, rows merged into existing ones, rows added)."""
    for db in (stage, target):
        if not SAFE_DB.match(db):
            raise SystemExit(f"refusing {db}: only mu_test*/mu_parity* databases")
    if stage == target:
        raise SystemExit("stage and target must differ")
    tables = describe(stage, names or seeded_tables())
    report = []
    for name in order(tables):
        seeded, before = count(stage, name), count(target, name)
        script = ["SET SESSION foreign_key_checks = 0", "SET SESSION unique_checks = 1"]
        script += statements(tables[name], stage, target, NATURAL.get(name, ()))
        script.append(f"SELECT COUNT(*) FROM {q(stage)}.{q('_merge_' + name)} WHERE kept = 0")
        merged = int(run(stage, ";\n".join(script) + ";\n").split()[-1])
        report.append((name, seeded, merged, count(target, name) - before))
    run(stage, "SET SESSION foreign_key_checks = 0;\n" + ";\n".join(bookkeeping_statements(tables, stage, target)) + ";\n")
    run(stage, "".join(f"DROP TABLE IF EXISTS {q('_merge_' + n)};\n" for n in tables))
    return report


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--stage", required=True, help="the copy seed.py and seed_w1.py were loaded into")
    ap.add_argument("--target", required=True, help="the dev clone that receives the rows")
    a = ap.parse_args()
    print(f"{'table':34} {'seeded':>7} {'merged':>7} {'added':>7}")
    for name, seeded, merged, added in merge(a.stage, a.target):
        print(f"{name:34} {seeded:7} {merged:7} {added:7}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
