"""INTENDED rules for wave 4b's `cl:` (the career lab, `career_lab`), written from the 2026-12-25 4b run 2 (b6179f8,
seeds 1 and 2). Each rule explains the WHOLE request and checks the data behind the answer (docs/adr/0009); the
code is the bug number. Both servers send the export as a CSV, which the harness reads into `{"<csv>": rows}`.

- `W4-CAR-1` the export streams in id order (Django's had no order): `r csv filtered` is the ongoing posts of the
  filtered organisation recomputed from the copy, in id order, and Django's file holds the same rows;
  `w csv export imported` holds the two imported posts (the Admin's and the Associate's, each server's own ids and
  write times) in id order, and Django's file the same posts.
- `W4-CAR-3` `w import 2001 rows`: Rust refuses a file of more than 2000 rows and stores none of it (the row check
  counts the seed's posts per organisation); Django stored all 2001.
"""

from __future__ import annotations

from ..core import sql
from ..wave3.rules_regions import path_query
from .b_common import mark
from .rules_answers import delta, ok, same_multiset, says
from .rules_companies_more import like, lit
from .rules_real_data import CAREER_RULES as REAL_DATA_RULES

TOO_MANY = "A file may hold at most 2000 rows."
OWN = ("id", "created_at", "updated_at")  # what each server makes for itself


def csv_rows(res: dict) -> list[list[str]] | None:
    return (res["json"] or {}).get("<csv>") if res["status"] == 200 else None


def r_filtered(req, dj, rs, diffs, ctx):
    if req["name"] != "cl:r csv filtered":
        return None
    mine, theirs, q = csv_rows(rs), csv_rows(dj), path_query(req)[1]
    if not mine or not theirs or q.get("status") != "ongoing" or not q.get("organization"):
        return None
    ids = [r[0] for r in sql(ctx["args"].dj_db, f"""SELECT id FROM hiring WHERE lastdate >= UTC_DATE()
                                                     AND organization LIKE {like(q['organization'])} ORDER BY id""")]
    fine = mine[0] == theirs[0] and [r[0] for r in mine[1:]] == ids and same_multiset(mine[1:], theirs[1:])
    return "W4-CAR-1: the export is in id order" if fine else None


def r_imported(req, dj, rs, diffs, ctx):
    if req["name"] != "cl:w csv export imported":
        return None
    mine, theirs = csv_rows(rs), csv_rows(dj)
    if not mine or not theirs or mine[0] != theirs[0]:
        return None
    head, fx, m = mine[0], req["meta"]["fx"], mark(req["meta"]["seed"])
    col = {name: head.index(name) for name in ("id", "role", "organization", "created_by", "updated_by")}
    keep = [i for i, name in enumerate(head) if name not in OWN]
    names = {who: sql(ctx["args"].dj_db, f"SELECT full_name FROM `user` WHERE id = {lit(fx[who][0])}")[0][0]
             for who in ("admin", "assoc")}
    by = {f"{m} cl imported role": names["admin"], f"{m} cl re-imported role": names["assoc"]}
    rows = mine[1:]
    fine = (sorted(r[col["role"]] for r in rows) == sorted(by) and [r[0] for r in rows] == sorted(r[0] for r in rows)
            and all(r[col["organization"]] == f"{m} cl imported org"
                    and r[col["created_by"]] == r[col["updated_by"]] == by[r[col["role"]]] for r in rows)
            and same_multiset([[r[i] for i in keep] for r in rows], [[r[i] for i in keep] for r in theirs[1:]]))
    return "W4-CAR-1: the export is in id order" if fine else None


def r_too_many(req, dj, rs, diffs, ctx):
    if req["name"] != "cl:w import 2001 rows":
        return None
    org = f"{mark(req['meta']['seed'])} cl bulk org"
    sent = req.get("body", b"").count(org.encode()) if isinstance(req.get("body"), bytes) else 0
    got = delta(diffs, "cl")
    fine = (sent == 2001 and says(rs, 400, TOO_MANY) and says(dj, 200, "Imported 2001 hiring posting(s).")
            and ok(dj) == {"created": 2001, "errors": []} and got is not None
            and got[0] == {"added": [[org, "2001"]], "removed": []} and got[1] == {"added": [], "removed": []})
    return "W4-CAR-3: at most 2000 rows a file" if fine else None


RULES = ((("W4-CAR-1", r_filtered), ("W4-CAR-1", r_imported), ("W4-CAR-3", r_too_many)) + REAL_DATA_RULES)
