"""Rows only one copy holds, left by an earlier write: an intended difference (wave 1 keeps an
organisation in use and a partner a group lead took off their own groups, W2-TSK-2 a task type in use
with its tasks, W2-IGA-10 a group's roles) or a row each server made with its own
id. Seeds share the copies, so a later read that lists every row shows them. The partner a group lead
took off their own groups also leaves a group link only one copy holds, while both hold the partner;
the partner that lead edited is a row both copies hold with different fields.

The rule takes such rows, and such partners from a group's card, out of both answers, compares again
and shows such an edited partner as Django's copy has it in both, compares again and hands what is
left to the other rules. A row missing from one answer while both copies hold it is never taken out,
nor a partner whose link both copies hold or neither holds, nor a partner whose fields an answer
shows other than its own copy holds them.
"""

from __future__ import annotations

from ..core import classify, compare, placeholders, sql

TABLES = ("organization", "task_type", "task_list", "interest_group", "role", "community_partner")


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


def partner_sets(v, out: dict[str, set[str]] | None = None) -> dict[str, set[str]]:
    """Each group card's partner ids, by group id, at any depth."""
    out = {} if out is None else out
    if isinstance(v, dict):
        if isinstance(v.get("id"), str) and isinstance(v.get("community_partners"), list):
            out[v["id"]] = {p["id"] for p in v["community_partners"] if isinstance(p, dict) and "id" in p}
        for x in v.values():
            partner_sets(x, out)
    elif isinstance(v, list):
        for x in v:
            partner_sets(x, out)
    return out


def links_of(db: str, pairs: list[tuple[str, str]]) -> set[tuple[str, str]]:
    """The (group, partner) links `db` holds among `pairs`."""
    if not pairs:
        return set()
    where = " OR ".join(["(ig_id = %s AND community_partner_id = %s)"] * len(pairs))
    got = sql(db, f"SELECT ig_id, community_partner_id FROM ig_community_partner_link WHERE {where}",
              *(x for pair in pairs for x in pair))
    return {(r[0], r[1]) for r in got}


def lonely_links(dj_db: str, rs_db: str, dj, rs) -> dict[str, set[str]]:
    """Partners, by group, that each answer shows as its own copy links them, the copies disagreeing."""
    a, b = partner_sets(dj), partner_sets(rs)
    pairs = sorted((ig, p) for ig in a.keys() & b.keys() for p in a[ig] ^ b[ig])
    held_dj, held_rs = links_of(dj_db, pairs), links_of(rs_db, pairs)
    out: dict[str, set[str]] = {}
    for ig, p in pairs:
        if ((ig, p) in held_dj) == (p in a[ig]) and ((ig, p) in held_rs) == (p in b[ig]):
            out.setdefault(ig, set()).add(p)
    return out


def unlink(v, links: dict[str, set[str]]):
    """`v` without the partners `links` names on each group's card."""
    if isinstance(v, dict):
        out = {k: unlink(x, links) for k, x in v.items()}
        drop = links.get(v.get("id")) if isinstance(v.get("id"), str) else None
        if drop and isinstance(out.get("community_partners"), list):
            out["community_partners"] = [p for p in out["community_partners"]
                                         if not (isinstance(p, dict) and p.get("id") in drop)]
        return out
    if isinstance(v, list):
        return [unlink(x, links) for x in v]
    return v


PARTNER_FIELDS = ("name", "logo_key", "description", "linkedin", "github", "website", "instagram")


def partners_by_id(v, out: dict[str, dict] | None = None) -> dict[str, dict]:
    """Every partner shown on a group's card, by id, at any depth."""
    out = {} if out is None else out
    if isinstance(v, dict):
        shown = v.get("community_partners")
        for p in shown if isinstance(shown, list) else []:
            if isinstance(p, dict) and isinstance(p.get("id"), str):
                out[p["id"]] = p
        for x in v.values():
            partners_by_id(x, out)
    elif isinstance(v, list):
        for x in v:
            partners_by_id(x, out)
    return out


def partner_rows(db: str, ids: list[str]) -> dict[str, dict]:
    if not ids:
        return {}
    got = sql(db, f"SELECT id, {', '.join(PARTNER_FIELDS)} FROM community_partner WHERE id IN ({placeholders(len(ids))})",
              *ids)
    return {r[0]: {f: (None if x == "NULL" else x) for f, x in zip(PARTNER_FIELDS, r[1:])} for r in got}


def edited_partners(dj_db: str, rs_db: str, dj, rs) -> dict[str, dict]:
    """Partners both answers show with different fields, each as its own copy holds them: Django's
    copy of each, by id."""
    a, b = partners_by_id(dj), partners_by_id(rs)
    ids = sorted(i for i in a.keys() & b.keys() if a[i] != b[i])
    held_dj, held_rs = partner_rows(dj_db, ids), partner_rows(rs_db, ids)

    def shows(p: dict, row: dict | None) -> bool:
        return row is not None and all(p.get(f) == row[f] for f in PARTNER_FIELDS if f in p)

    return {i: a[i] for i in ids if shows(a[i], held_dj.get(i)) and shows(b[i], held_rs.get(i))}


def settle(v, edited: dict[str, dict]):
    """`v` with each edited partner on a group's card replaced by Django's copy."""
    if isinstance(v, dict):
        out = {k: settle(x, edited) for k, x in v.items()}
        if isinstance(out.get("community_partners"), list):
            out["community_partners"] = [edited.get(p.get("id"), p) if isinstance(p, dict) else p
                                         for p in out["community_partners"]]
        return out
    if isinstance(v, list):
        return [settle(x, edited) for x in v]
    return v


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
        links = lonely_links(args.dj_db, args.rs_db, dj["json"], rs["json"])
        edited = edited_partners(args.dj_db, args.rs_db, dj["json"], rs["json"])
        if not drop and not links and not edited:
            return None
        pdj = {**dj, "json": unlink(prune(dj["json"], drop), links)}
        prs = {**rs, "json": settle(unlink(prune(rs["json"], drop), links), edited)}
        verdict, why = classify(req, pdj, prs, compare(pdj, prs, req.get("mask", ())), ctx, rules)
        if verdict == "REGRESSION":
            return None
        rest = f"; then {why[0]}" if why else ""
        moved = sum(len(x) for x in links.values())
        return (f"{len(drop)} row(s) and {moved} group partner link(s) only one copy holds, "
                f"{len(edited)} partner(s) the copies hold edited{rest}")

    return r_carried
