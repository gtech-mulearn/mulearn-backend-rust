"""What one job changed on one copy (a `Change`), and the comparison of the two changes.

A change is, per table, the rows updated (keyed by primary key, only the columns that changed), the
rows added (paired by the job's pairing columns, generated ids dropped) and the rows deleted. A
timestamp inside the side's own run window reads `~now`, so Django's and Rust's run times compare
equal; every other value compares exactly. The comparison yields items, each one difference:

- `col`: the same row on both sides, one column different (`dj` and `rs` are the new values, or
  `(unchanged)`; `old` is the value before);
- `only`: a row one side changed, added or deleted and the other did not;
- `table`, `queue`, `mail`, `error`: a table outside the job's list changed, queued messages or mail
  differ, or a side failed.
"""

from __future__ import annotations

import collections
import json
from dataclasses import dataclass, field
from datetime import datetime, timedelta

from . import db
from .jobs import MASK, PAIR

SLACK = timedelta(minutes=2)
UNCHANGED = "(unchanged)"


def stamp(value: str) -> datetime | None:
    if len(value) < 19 or value[4] != "-" or value[10] != " ":
        return None
    try:
        return datetime.strptime(value[:19], "%Y-%m-%d %H:%M:%S")
    except ValueError:
        return None


@dataclass
class Window:
    """When one side ran a job (UTC, naive)."""
    start: datetime
    end: datetime

    def norm(self, value: str) -> str:
        at = stamp(value)
        if at is not None and self.start - SLACK <= at <= self.end + SLACK:
            return "~now"
        return value


@dataclass
class Snapshot:
    tables: dict[str, tuple[list[str], dict[tuple, dict]]] = field(default_factory=dict)
    sums: dict[str, str] = field(default_factory=dict)


def snapshot(dbname: str, tables: tuple[str, ...], keys: dict[str, list[str]]) -> Snapshot:
    snap = Snapshot(sums=db.checksums(dbname))
    for name in tables:
        cols, rows = db.table(dbname, name)
        pk = keys.setdefault(name, db.primary_key(dbname, name))
        idx = [cols.index(c) for c in pk]
        snap.tables[name] = (cols, {tuple(r[i] for i in idx): dict(zip(cols, r)) for r in rows})
    return snap


@dataclass
class Change:
    """One side's change to one job's tables."""
    updated: dict[str, dict[tuple, dict]]   # table -> pk -> {col: (old, new)}
    added: dict[str, dict[tuple, list]]     # table -> pairing key -> rows (normalised)
    deleted: dict[str, dict[tuple, dict]]   # table -> pk -> row before
    after: dict[str, dict[tuple, dict]]     # table -> pk -> row after (for the rules)
    unlisted: list[str]


def change(before: Snapshot, after: Snapshot, window: Window) -> Change:
    out = Change({}, {}, {}, {}, sorted(t for t, s in after.sums.items()
                                        if before.sums.get(t) != s and t not in after.tables))
    for name, (cols, rows_after) in after.tables.items():
        rows_before = before.tables[name][1]
        out.after[name] = rows_after
        out.updated[name] = {}
        for pk, row in rows_after.items():
            old = rows_before.get(pk)
            if old is not None and old != row:
                out.updated[name][pk] = {c: (old[c], window.norm(row[c])) for c in cols if old[c] != row[c]}
        out.deleted[name] = {pk: row for pk, row in rows_before.items() if pk not in rows_after}
        fresh = [{c: window.norm(v) for c, v in row.items() if c != "id" and c not in MASK.get(name, ())}
                 for pk, row in rows_after.items() if pk not in rows_before]
        out.added[name] = pair(name, fresh)
    return out


def pair(name: str, rows: list[dict]) -> dict[tuple, list[dict]]:
    """Added rows grouped by their pairing columns."""
    groups = collections.defaultdict(list)
    for row in rows:
        cols = PAIR.get(name) or tuple(sorted(row))
        groups[tuple(row.get(c, "") for c in cols)].append(row)
    return dict(groups)


def match(name: str, key: tuple, mine: list[dict], theirs: list[dict]) -> list[dict]:
    """Items for one group of added rows: equal rows pair off; one row left on each side compares
    column by column; anything else left is a row only one side added."""
    def text(row):
        return json.dumps(row, sort_keys=True)

    left = collections.Counter(map(text, mine))
    right = collections.Counter(map(text, theirs))
    a = [json.loads(t) for t in (left - right).elements()]
    b = [json.loads(t) for t in (right - left).elements()]
    if len(a) == 1 and len(b) == 1:
        return [{"kind": "col", "table": name, "key": key, "col": col, "dj": a[0].get(col), "rs": b[0].get(col),
                 "old": None, "row": b[0]} for col in sorted(set(a[0]) | set(b[0])) if a[0].get(col) != b[0].get(col)]
    return ([{"kind": "only", "op": "add", "side": "dj", "table": name, "key": key, "row": r} for r in a]
            + [{"kind": "only", "op": "add", "side": "rs", "table": name, "key": key, "row": r} for r in b])


def compare(job: str, dj: Change, rs: Change) -> list[dict]:
    items = []
    for name in dj.updated:
        def rows_of(pk):
            dj_row, rs_row = dj.after[name].get(pk), rs.after[name].get(pk)
            return {"row": rs_row or dj_row or {}, "dj_row": dj_row or {}, "rs_row": rs_row or {}}

        for pk in sorted(set(dj.updated[name]) | set(rs.updated[name])):
            a, b = dj.updated[name].get(pk), rs.updated[name].get(pk)
            if a is None or b is None:
                side, got = ("dj", a) if b is None else ("rs", b)
                if not (pk in dj.deleted[name] or pk in rs.deleted[name]):
                    items.append({"kind": "only", "op": "update", "side": side, "table": name, "key": pk,
                                  "cols": got, **rows_of(pk)})
                continue
            for col in sorted(set(a) | set(b)):
                x = a[col][1] if col in a else UNCHANGED
                y = b[col][1] if col in b else UNCHANGED
                if x != y:
                    old = (a.get(col) or b.get(col))[0]
                    items.append({"kind": "col", "table": name, "key": pk, "col": col, "dj": x, "rs": y,
                                  "old": old, **rows_of(pk)})
        for key in sorted(set(dj.added[name]) | set(rs.added[name])):
            items += match(name, key, dj.added[name].get(key, []), rs.added[name].get(key, []))
        for key in sorted(set(dj.deleted[name]) ^ set(rs.deleted[name])):
            side = "dj" if key in dj.deleted[name] else "rs"
            items.append({"kind": "only", "op": "delete", "side": side, "table": name, "key": key,
                          "row": (dj.deleted[name] if side == "dj" else rs.deleted[name])[key]})
    for side, change_ in (("dj", dj), ("rs", rs)):
        for name in change_.unlisted:
            items.append({"kind": "table", "side": side, "table": name})
    return items


def show(item: dict) -> str:
    """One item as a report line (values clipped)."""
    def clip(v, n=90):
        text = v if isinstance(v, str) else json.dumps(v, sort_keys=True, default=str)
        return text if len(text) <= n else text[:n] + "…"

    kind = item["kind"]
    if kind == "col":
        return f"{item['table']}[{clip(item['key'], 60)}].{item['col']}: dj={clip(item['dj'])} rs={clip(item['rs'])}"
    if kind == "only":
        what = item.get("cols") or {k: v for k, v in item["row"].items() if v not in ("NULL", "")}
        return f"{item['table']} {item['op']} only on {item['side']}: [{clip(item['key'], 60)}] {clip(what, 160)}"
    if kind == "table":
        return f"{item['table']} changed on {item['side']} (not in the job's table list)"
    detail = item.get("detail", "")
    return f"{kind}: {detail if len(detail) <= 400 else '…' + detail[-400:]}"
