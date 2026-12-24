"""Wave 2 rules for the accounts cases (`accounts`): the lists' order (W2-REG-13), the place search
(W2-REG-14), the bodies Django answered with a 500 (W2-REG-15, -16), the clean choice lists (W2-REG-10),
the Discord link's new start route (W2-REG-26) and the graduation year's range (W2-REG-34).
"""

from __future__ import annotations

from ..core import general, rust_fold, sql
from .rules import NO_CHANGE, rows
from .rules_users import left, paths, says

LISTS = ("roles", "colleges", "departments", "companies", "countries", "communities", "aois", "states",
         "districts", "schools", "response")
REQUIRED = "Query parameter 'q' is required"
NOT_TEXT = [{"search": ["Not a valid string."]}]
NOT_OBJECT = [{"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}]
BAD_ITEM = "Each domain must be text of at most 100 characters."
TOO_MANY = "Choose at most 10 domains."
BIG_YEAR = [{"graduation_year": ["Ensure this value is less than or equal to 2147483647."]}]
AUTHORIZE = "https://discord.com/oauth2/authorize"
WRITE_CHECKS = ("a_domains", "a_goals", "a_orgs")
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


def clean(items: list) -> list[str]:
    """Rust's list: each item trimmed, blank ones and repeats (case and accents folded) dropped."""
    out, seen = [], set()
    for item in items:
        text = str(item).strip()
        if text and rust_fold(text) not in seen:
            seen.add(rust_fold(text))
            out.append(text)
    return out


def kept(diffs: list[dict]) -> bool:
    """Rust's copy changed none of the checked rows."""
    return all(rows(diffs, c)[1] == NO_CHANGE for c in WRITE_CHECKS)


def r_clean_items(req, dj, rs, diffs, ctx):
    """W2-REG-10: items are trimmed and blank ones and repeats dropped; Django stored each as sent."""
    if case(req) != "w-domains-dedupe" or dj["status"] != 200 or rs["status"] != 200 \
            or not paths(diffs) <= {"<rows:a_domains>"}:
        return None
    a, b = rows(diffs, "a_domains")
    sent = req["body"]["domains"]
    if a["removed"] or b["removed"] or sorted(r[1].strip() for r in a["added"]) != sorted(str(i).strip() for i in sent):
        return None
    return f"{len(b['added'])} clean items; Django stored all {len(a['added'])}" \
        if sorted(r[1] for r in b["added"]) == sorted(clean(sent)) else None


def r_refused_items(req, dj, rs, diffs, ctx):
    """W2-REG-10: an item over 100 characters, or an eleventh, is refused and the list kept. Django's long
    item failed after its delete had committed (its envelope's 500 with HTTP 400, the list lost); it stored all
    eleven."""
    want = {"w-domains-long": (BAD_ITEM, 500), "w-domains-eleven": (TOO_MANY, 200)}.get(case(req))
    theirs = dj["json"].get("statusCode") if isinstance(dj["json"], dict) else None
    if want and says(rs, 400, want[0]) and theirs == want[1] and kept(diffs):
        return f"400 and the list kept; Django {theirs}"
    return None


def r_new_start(req, dj, rs, diffs, ctx):
    """W2-REG-26: `connect-discord/start/` is new (Django: 404); its URL carries a signed state."""
    if case(req) != "w-discord-start" or dj["status"] != 404 or rs["status"] != 200:
        return None
    response = rs["json"].get("response") if isinstance(rs["json"], dict) else None
    url = response.get("url", "") if isinstance(response, dict) else ""
    if url.startswith(AUTHORIZE + "?") and "state=" in url:
        return "the new start route"
    return None


EMAIL_ROUTES = {  # case: (Rust's status, then the answer's keys, its error_code, or None for the login refusal)
    "w-ev-status": (200, ["email", "verified", "verified_at", "via", "has_password"]),
    "w-ev-status-anon": (403, None),
    "w-ev-send-invalid": (400, "invalid_email"),
    "w-ev-verify-none": (400, "code_expired"),
    "w-ev-confirm-none": (400, "code_expired"),
}


def r_new_email(req, dj, rs, diffs, ctx):
    """W2-REG-37: the email verification routes are new (Django: 404)."""
    want = EMAIL_ROUTES.get(case(req))
    j = rs["json"]
    if want is None or dj["status"] != 404 or rs["status"] != want[0] or not isinstance(j, dict) or not kept(diffs):
        return None
    status, shape = want
    if isinstance(shape, list):
        ok = list((j.get("response") or {}).keys()) == shape
    elif shape is None:
        ok = j.get("statusCode") == 1000
    else:
        ok = (j.get("message") or {}).get("error_code") == shape and j.get("statusCode") == status
    return "a new email verification route" if ok else None


def r_big_year(req, dj, rs, diffs, ctx):
    """W2-REG-34: a year beyond the INT column is a field error (Django: MySQL refused it, 500)."""
    if case(req) == "w-org-big-year" and dj["status"] == 500 and rs["status"] == 400 and general(rs) == BIG_YEAR \
            and kept(diffs):
        return "400 graduation_year"
    return None


RULES = [("W2-REG-13", r_order), ("W2-REG-14", r_places), ("W2-REG-15", r_not_text), ("W2-REG-16", r_not_object),
         ("W2-REG-10", r_clean_items), ("W2-REG-10", r_refused_items), ("W2-REG-26", r_new_start),
         ("W2-REG-34", r_big_year), ("W2-REG-37", r_new_email)]
