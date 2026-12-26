"""Rules and rule helpers every lane B area shares: the method/path pairs Django routes but always fails on, and
reading the audit rows a write added.

- `W5-DYN-3`, `W5-ERR-5`, `W5-TRP-1` (with `W5-TRP-3`), `W5-URL-3`: a `405 <METHOD> <shape>` request: Django's
  unhandled-exception answer (500, the generic text, an `error_id`), Rust's 405 in the envelope with DRF's text, and
  no row changed on either side.
"""

from __future__ import annotations

import json

from ..core import sql
from ..wave4.rules_answers import NOT_ALLOWED, delta, django_failed, envelope_only, says

# Rust's refusal of a caller without the role or capability a route needs.
NO_ROLE = "You do not have the required role to access this page."
BROKEN = {"dm:": "W5-DYN-3", "el:": "W5-ERR-5", "tr:": "W5-TRP-1", "sl:": "W5-URL-3"}


def broken_rule(area: str):
    """The 405 rule of one area (its code is the area's catalogued id)."""
    def rule(req, dj, rs, diffs, ctx):
        if not req["name"].startswith(f"{area}405 "):
            return None
        method = req["method"]
        fine = (django_failed(dj) and says(rs, 405, NOT_ALLOWED.format(method)) and rs["json"].get("statusCode") == 405
                and envelope_only(diffs) and not any(d["path"].startswith("<rows:") for d in diffs))
        return f"{method} here always failed in Django; Rust answers 405" if fine else None
    return rule


def changes(diffs: list[dict], check: str) -> tuple[dict, dict]:
    """(Django's, Rust's) row change for `check`; both empty when the two servers changed the same rows."""
    got = delta(diffs, check)
    none = {"added": [], "removed": []}
    return got if got is not None else (none, none)


def split(change: dict, kind: str = "audit") -> tuple[dict, dict]:
    """A row change cut in two: the rows of `kind` (the first column) and the rest."""
    mine = {k: [r for r in change[k] if r[0] == kind] for k in ("added", "removed")}
    rest = {k: [r for r in change[k] if r[0] != kind] for k in ("added", "removed")}
    return mine, rest


def audit_added(change: dict) -> list[dict]:
    """The audit rows a change added, as {action, entity, entity_id, subject, old, new} (old and new parsed)."""
    out = []
    for r in change["added"]:
        if r[0] == "audit":
            out.append({"action": r[1], "entity": r[2], "entity_id": r[3], "subject": r[4],
                        "old": json.loads(r[5]) if r[5] != "-" else None, "new": json.loads(r[6]) if r[6] != "-" else None})
    return out


def only_audits(diffs: list[dict], check: str) -> list[dict] | None:
    """When the only row difference is the audit rows Rust added (Django writes none, and both changed every
    other row alike): those rows. Otherwise None."""
    dj, rs = changes(diffs, check)
    a_dj, rest_dj = split(dj)
    a_rs, rest_rs = split(rs)
    if a_dj["added"] or a_dj["removed"] or a_rs["removed"] or rest_dj != rest_rs:
        return None
    return audit_added(rs)


def scalar(db: str, query: str, *args: str) -> str | None:
    """The first value of a lookup's first row; None when no row matches (a rule never raises, which would end the
    run)."""
    got = sql(db, query, *args)
    return got[0][0] if got else None


RULES = tuple((code, broken_rule(area)) for area, code in BROKEN.items())
