"""INTENDED rules for wave 4 checks that only differ on the dev clone's real data (the end-to-end run of 2026-12-27
on `mu_test_e2e`: the dev clone's rows, the merged seed world and the e2e run's writes). The parity copy of the
migration had no such rows. Each rule explains the whole answer and checks the data behind it (docs/adr/0009).

- `order-ties`: Rust orders every list explicitly and breaks ties by id (circles, events and site module pages,
  "Order"); Django leaves rows with equal sort keys to MySQL. `meta/linkable-events/` ties on `start_datetime`,
  the task form's `organizations` on titles the collation holds equal (`Company 1`, `company 1`), the career lab's
  hiring list on `posted_date`.
- `order-unordered`: `learningcircle/invite/status/` has no order in Django (views:1583); Rust lists the
  invitations by when they were sent, then id.
- `W4-LC-18`: the meeting feeds show `meet_link` to the circle's creator and accepted members only.
"""

from __future__ import annotations

from itertools import groupby

from ..core import rust_fold, sql
from .rules_answers import ok, same_multiset


def body_diffs(diffs: list[dict]) -> list[dict]:
    return [d for d in diffs if not d["path"].startswith("<rows:")]


def under(diffs: list[dict], prefix: str) -> bool:
    """There are body differences, and all of them are inside `prefix`."""
    found = body_diffs(diffs)
    return bool(found) and all(d["path"].startswith(prefix) for d in found)


def tie_permuted(theirs: list, mine: list, key) -> bool:
    """`mine` is `theirs` with only rows of equal `key` reordered, each run of equal keys in id order.

    >>> a, b, c = {"id": "a", "k": 1}, {"id": "b", "k": 1}, {"id": "c", "k": 2}
    >>> tie_permuted([b, a, c], [a, b, c], lambda r: r["k"])
    True
    >>> tie_permuted([a, b, c], [b, a, c], lambda r: r["k"])
    False
    """
    if theirs == mine or len(theirs) != len(mine) or not same_multiset(theirs, mine):
        return False
    if [key(r) for r in theirs] != [key(r) for r in mine]:
        return False
    for _, run in groupby(mine, key):
        ids = [r["id"] for r in run]
        if ids != sorted(ids):
            return False
    return True


def posted_dates(db: str, rows: list[dict]) -> dict[str, str]:
    ids = [r["id"] for r in rows]
    if not ids:
        return {}
    marks = ", ".join(["%s"] * len(ids))
    return {i: d for i, d in sql(db, f"SELECT id, IFNULL(posted_date, 'NULL') FROM hiring WHERE id IN ({marks})", *ids)}


def tied_list(req: dict, ctx) -> tuple[str, object] | None:
    """The list a tie check reads and its sort key, by check name."""
    name = req["name"]
    if name.startswith("ev:linkable"):
        return ".response[", lambda res: (res, lambda r: r["start_datetime"])
    if name.startswith(("ev:event-tasks-meta", "ev:w tasks meta")):
        return ".response.organizations[", lambda res: (res["organizations"], lambda r: rust_fold(r["title"]))
    if name.startswith("cl:r list"):
        def hiring(res):
            known = posted_dates(ctx["args"].rs_db, res["data"])
            return res["data"], lambda r: known.get(r["id"], f"<unknown {r['id']}>")
        return ".response.data[", hiring
    return None


def r_ties(req, dj, rs, diffs, ctx):
    found = tied_list(req, ctx) if req["method"] == "GET" else None
    theirs, mine = ok(dj), ok(rs)
    if found is None or theirs is None or mine is None or not under(diffs, found[0]):
        return None
    (a, key), (b, _) = found[1](theirs), found[1](mine)
    return "order: rows tied on the sort key end with the id" if tie_permuted(a, b, key) else None


def r_unordered_invites(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("lc:invite-status"):
        return None
    theirs, mine = ok(dj), ok(rs)
    if not isinstance(theirs, list) or not isinstance(mine, list) or not under(diffs, ".response["):
        return None
    order = [(r["created_at"], r["link_id"]) for r in mine]
    fine = same_multiset(theirs, mine) and order == sorted(order)
    return "order: invitations by when they were sent, then id (Django's had no order)" if fine else None


def insiders(db: str, uid: str, circles: set[str]) -> set[str]:
    """The circles among `circles` whose meeting links `uid` sees: created by them or with their accepted link."""
    if not circles:
        return set()
    marks = ", ".join(["%s"] * len(circles))
    rows = sql(db, f"""SELECT lc.id FROM learning_circle lc WHERE lc.id IN ({marks}) AND (lc.created_by = %s
                       OR EXISTS (SELECT 1 FROM user_circle_link l WHERE l.circle_id = lc.id AND l.user_id = %s
                                  AND l.accepted = 1))""", *circles, uid, uid)
    return {r[0] for r in rows}


def r_feed_links(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith(("lc:feed", "lc:public-feed")):
        return None
    theirs, mine = ok(dj), ok(rs)
    if theirs is None or mine is None:
        return None
    uid = req["meta"]["user"]
    rows = theirs["data"]
    inside = insiders(ctx["args"].rs_db, uid, {m["circle_id"] for m in rows}) if uid else set()
    want = [{**m, "meet_link": m["meet_link"] if m["circle_id"] in inside else None} for m in rows]
    fine = mine["data"] == want and {**mine, "data": None} == {**theirs, "data": None}
    return "W4-LC-18: no meeting link outside the circle" if fine else None


EVENT_RULES = (("order-ties", r_ties),)
CIRCLE_RULES = (("order-unordered", r_unordered_invites), ("W4-LC-18-feeds", r_feed_links))
CAREER_RULES = (("order-ties", r_ties),)
