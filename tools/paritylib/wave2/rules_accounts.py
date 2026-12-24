"""Wave 2 rules for the accounts cases (`accounts`): the lists' order (W2-REG-13), the place search
(W2-REG-14) and the bodies Django answered with a 500 (W2-REG-15, -16).
"""

from __future__ import annotations

from ..core import general, sql
from .rules_users import left

LISTS = ("roles", "colleges", "departments", "companies", "countries", "communities", "aois", "states",
         "districts", "schools", "response")
REQUIRED = "Query parameter 'q' is required"
NOT_TEXT = [{"search": ["Not a valid string."]}]
NOT_OBJECT = [{"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}]
PLACES = """SELECT d.id, CONCAT(d.name, ', ', s.name, ', ', c.name) FROM district d JOIN zone z ON z.id = d.zone_id
              JOIN state s ON s.id = z.state_id JOIN country c ON c.id = s.country_id"""


def case(req: dict) -> str:
    return req["name"].removeprefix("a:") if req["name"].startswith("a:") else ""


def places(db: str, terms: list[str], limit: int | None) -> list[dict]:
    """The districts whose name, or whose state's or country's, contains any term: the first `limit` by
    district name (Rust's answer), or all of them, by id, when `limit` is None."""
    one = "(d.name LIKE %s OR s.name LIKE %s OR c.name LIKE %s)"
    args = [f"%{t}%" for t in terms for _ in range(3)]
    order = f"ORDER BY d.name, d.id LIMIT {limit}" if limit else "ORDER BY d.id"
    rows = sql(db, f"{PLACES} WHERE {' OR '.join([one] * len(terms))} {order}", *args)
    return [{"id": r[0], "location": r[1]} for r in rows]


def r_order(req, dj, rs, diffs, ctx):
    """W2-REG-13: the same rows, ordered by label, then id."""
    if not case(req) or dj["status"] != 200:
        return None
    out, n = left(dj, rs, diffs, LISTS)
    return f"{n} list(s) in label, id order" if n and not out else None


def r_places(req, dj, rs, diffs, ctx):
    """W2-REG-14: the first five non-empty terms count, and the first seven districts by name show.
    Django kept empty terms (each matched every district) and showed any seven."""
    if not case(req).startswith("location-") or dj["status"] != 200:
        return None
    q = req["meta"]["q"]
    terms = [t.strip() for t in q.split(",")]
    kept = [t for t in terms if t][:5]
    if not kept:
        return "no term left: 400" if rs["status"] == 400 and general(rs) == [REQUIRED] else None
    args = ctx["args"]
    django_may = {canonical["id"] for canonical in places(args.dj_db, terms, None)}
    got, theirs = rs["json"].get("response"), dj["json"].get("response")
    if rs["status"] != 200 or got != places(args.rs_db, kept, 7):
        return None
    if not isinstance(theirs, list) or not {p["id"] for p in theirs} <= django_may:
        return None
    return f"{len(got)} districts by name for {len(kept)} term(s); Django showed {len(theirs)} of its {len(django_may)}"


def r_not_text(req, dj, rs, diffs, ctx):
    """W2-REG-15: Django's `.strip()` on a `search` that is not text was a 500. A list is refused as DRF
    refuses it; a number reads as its digits, as a DRF CharField reads it."""
    name = case(req)
    if dj["status"] != 500 or name not in ("college-search-list", "college-search-number"):
        return None
    if name == "college-search-list":
        return "400 Not a valid string." if rs["status"] == 400 and general(rs) == NOT_TEXT else None
    answer = rs["json"].get("response") if isinstance(rs["json"], dict) else None
    return "searched as text" if rs["status"] == 200 and isinstance(answer, dict) and "colleges" in answer else None


def r_not_object(req, dj, rs, diffs, ctx):
    """W2-REG-16: a body that is not an object is DRF's 400, not a 500."""
    if case(req).endswith("-list-body") and dj["status"] == 500 and rs["status"] == 400 \
            and general(rs) == NOT_OBJECT:
        return "400 non_field_errors"
    return None


RULES = [("W2-REG-13", r_order), ("W2-REG-14", r_places), ("W2-REG-15", r_not_text), ("W2-REG-16", r_not_object)]
