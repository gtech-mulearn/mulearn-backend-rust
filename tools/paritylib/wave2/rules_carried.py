"""Rows only one copy holds, left by an earlier write: an intended difference (wave 1 keeps an
organisation in use, W2-TSK-2 a task type in use with its tasks) or a row each server made with its own
id. Seeds share the copies, so a later read that lists every row shows them.

The rule takes such rows out of both answers, compares again and hands what is left to the other rules.
A row missing from one answer while both copies hold it is never taken out.
"""

from __future__ import annotations

from ..core import classify, compare, placeholders, sql

TABLES = ("organization", "task_type", "task_list", "interest_group")


def ids_in(v, out: set[str] | None = None) -> set[str]:
    """The `id` of every object inside a list, at any depth."""
    out = set() if out is None else out
    if isinstance(v, dict):
        for x in v.values():
            ids_in(x, out)
    elif isinstance(v, list):
        for x in v:
            if isinstance(x, dict) and isinstance(x.get("id"), str):
                out.add(x["id"])
            ids_in(x, out)
    return out


def lonely(here: str, there: str, ids: set[str]) -> set[str]:
    """The ids of rows `here` holds and `there` does not."""
    if not ids:
        return set()
    marks = placeholders(len(ids))
    union = " UNION ALL ".join(f"""SELECT h.id FROM `{here}`.`{t}` h LEFT JOIN `{there}`.`{t}` o ON o.id = h.id
                                   WHERE o.id IS NULL AND h.id IN ({marks})""" for t in TABLES)
    return {r[0] for r in sql(here, union, *(sorted(ids) * len(TABLES)))}


def prune(v, drop: set[str]):
    if isinstance(v, dict):
        return {k: prune(x, drop) for k, x in v.items()}
    if isinstance(v, list):
        return [prune(x, drop) for x in v if not (isinstance(x, dict) and x.get("id") in drop)]
    return v


def make(rules):
    """The carried-rows rule, which hands what is left to `rules`."""

    def r_carried(req, dj, rs, diffs, ctx):
        if req["method"] != "GET" or dj["status"] != 200 or rs["status"] != 200:
            return None
        a, b = ids_in(dj["json"]), ids_in(rs["json"])
        args = ctx["args"]
        drop = lonely(args.rs_db, args.dj_db, b - a) | lonely(args.dj_db, args.rs_db, a - b)
        if not drop:
            return None
        pdj, prs = {**dj, "json": prune(dj["json"], drop)}, {**rs, "json": prune(rs["json"], drop)}
        verdict, why = classify(req, pdj, prs, compare(pdj, prs, req.get("mask", ())), ctx, rules)
        if verdict == "REGRESSION":
            return None
        rest = f"; then {why[0]}" if why else ""
        return f"{len(drop)} row(s) only one copy holds{rest}"

    return r_carried
