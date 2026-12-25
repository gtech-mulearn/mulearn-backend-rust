"""INTENDED rules for wave 4c's `im:` requests (manage-interns).

Each rule explains the WHOLE request and checks the data behind the answer (docs/adr/0009); the code is the bug
number. The 405 rules are `rules_interns`' (the same pairs, named `405 <METHOD> <shape>`).
- `W4-INT-11`, `W4-INT-12` see `rules_interns`.
- `W4-INT-19` a leave approval says "approved" and a monthly review rejection "rejected" (Django: "approveed",
  "rejectd"); with the request's own masks (the times each server wrote) nothing else differs.
- `W4-INT-10` a membership write that adds or removes Intern or Intern Lead links sends, after the commit, one
  Discord `bulk-role` message per title and action, for exactly the people whose link changed (Django: none);
  the rows match. The links each write changes are recomputed from `interns_manage.setup_im` and the request
  (`LINKS`).
"""

from __future__ import annotations

import re

from .rules_answers import ok
from .rules_interns import r_405_failed, r_405_refused

TYPOS = {"Leave request approveed successfully.": "Leave request approved successfully.",
         "Monthly review rejectd successfully.": "Monthly review rejected successfully."}
SEP = "<|=|>"
# The role links each membership write changes (setup_im's interns; the import sheet's valid rows): request name
# (after `im:`) -> {(action, title): fixture keys}. `a3` is made Lead and back; `a2` (no Lead) is deactivated;
# `imp1` is imported into A, `imp2` into B as Lead.
LINKS = {"w onboard": {("update", "Intern"): {"new1"}}, "w onboard by lead": {("update", "Intern"): {"new2"}},
         "w lead by admin": {("update", "Intern Lead"): {"a3"}},
         "w unlead by admin": {("delete", "Intern Lead"): {"a3"}},
         "w deactivate": {("delete", "Intern"): {"a2"}},
         "w import": {("update", "Intern"): {"imp1", "imp2"}, ("update", "Intern Lead"): {"imp2"}}}


def masked(req: dict, diffs: list[dict]) -> list[dict]:
    """`diffs` without the paths the request's masks cover (both values strings), as a live run drops them."""
    masks = [re.compile(m) for m in req.get("mask", ())]
    return [d for d in diffs if not (any(m.fullmatch(d["path"]) for m in masks)
                                     and isinstance(d["dj"], str) and isinstance(d["rs"], str))]


def r_spelling(req, dj, rs, diffs, ctx):
    left = masked(req, diffs)
    if ok(dj) is None or ok(rs) is None or [d["path"] for d in left] != [".message.general[0]"]:
        return None
    d = left[0]
    if TYPOS.get(d["dj"]) == d["rs"]:
        return f"{d['rs']!r} spelled right"
    return None


def bulk(messages: list) -> dict | None:
    """`bulk-role` messages as {(action, title): set of ids}; None if any message is something else or repeats."""
    out: dict = {}
    for msg in messages:
        p = msg.split(SEP)
        if len(p) != 4 or p[0] != "bulk-role" or (p[1], p[2]) in out:
            return None
        out[(p[1], p[2])] = set(p[3].split(","))
    return out


def r_discord(req, dj, rs, diffs, ctx):
    want = LINKS.get(req["name"][3:])
    if want is None or [d["path"] for d in diffs] != ["<discord>"] or ok(dj) is None or ok(rs) is None:
        return None
    d, fx = diffs[0], req["meta"]["fx"]
    if d["dj"] == [] and bulk(d["rs"]) == {k: {fx[u][0] for u in v} for k, v in want.items()}:
        return "Discord hears " + ", ".join(f"{a} {t} x{len(v)}" for (a, t), v in sorted(want.items()))
    return None


RULES = (("W4-INT-11", r_405_failed), ("W4-INT-12", r_405_refused), ("W4-INT-19", r_spelling),
         ("W4-INT-10", r_discord))
