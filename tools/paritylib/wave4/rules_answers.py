"""Helpers the circle and project rules share: reading an answer's envelope, a refusal, the rows a write changed and
an order the servers define differently.

A rule built on these still checks the data behind the answer itself: these only take the answers and diffs apart.
"""

from __future__ import annotations

import json
import re

from .common import NEW

DJANGO_500 = "Something went wrong. Please try again."
# Rust's 405 envelope (`platform::envelope`), as DRF words it.
NOT_ALLOWED = 'Method "{}" not allowed.'
MASKED = re.compile(r"(id|circle_id|link_id|created_at|updated_at|published_at|submitted_at|joined_at|accepted_at|"
                    r"requested_at|invited_at|added_at|responded_at)")
assert NEW[0].endswith(MASKED.pattern), "MASKED follows common.NEW"


def general(res: dict) -> list | None:
    j = res["json"]
    return (j.get("message") or {}).get("general") if isinstance(j, dict) else None


def body(res: dict):
    j = res["json"]
    return j.get("response") if isinstance(j, dict) else None


def ok(res: dict):
    """The `response` of a 200, else None."""
    return body(res) if res["status"] == 200 else None


def django_failed(dj: dict) -> bool:
    """Django's unhandled-exception answer: 500, the generic text and an `error_id`."""
    return dj["status"] == 500 and general(dj) == [DJANGO_500] and "error_id" in (body(dj) or {})


def says(res: dict, status: int, text: str) -> bool:
    """`res` answered `status` with `text` as its only general message."""
    return res["status"] == status and general(res) == [text]


def only(diffs: list[dict], *prefixes: str) -> bool:
    """Every body diff starts with one of `prefixes` (row checks are left to the rule)."""
    return all(d["path"].startswith(prefixes) for d in diffs if not d["path"].startswith("<rows:"))


def envelope_only(diffs: list[dict]) -> bool:
    """The diffs are the status and the envelope only (what a refusal or a 405 changes)."""
    return only(diffs, ".status", ".hasError", ".statusCode", ".message", ".response")


def delta(diffs: list[dict], check: str) -> tuple[dict, dict] | None:
    """(Django's, Rust's) row change for `check`, when they differ; None when both changed the same rows."""
    for d in diffs:
        if d["path"] == f"<rows:{check}>":
            return d["dj"], d["rs"]
    return None


def unchanged(diffs: list[dict], check: str) -> bool:
    """Rust changed none of the checked rows (Django may have)."""
    got = delta(diffs, check)
    return got is None or (not got[1]["added"] and not got[1]["removed"])


def rs_unchanged_dj_changed(diffs: list[dict], check: str) -> bool:
    """Rust changed none of the checked rows and Django did (the write Rust refused)."""
    got = delta(diffs, check)
    return got is not None and not got[1]["added"] and not got[1]["removed"] and bool(got[0]["added"] or got[0]["removed"])


def rows_of(change: dict, kind: str) -> tuple[list, list]:
    """The added and removed rows of one kind (the first column)."""
    return [r for r in change["added"] if r[0] == kind], [r for r in change["removed"] if r[0] == kind]


def without(change: dict, *kinds: str) -> dict:
    return {k: [r for r in change[k] if r[0] not in kinds] for k in ("added", "removed")}


def wallet_moves(change: dict) -> dict[str, int]:
    """Each wallet's change in a row delta: new balance minus old."""
    out: dict[str, int] = {}
    for sign, key in ((1, "added"), (-1, "removed")):
        for r in change[key]:
            if r[0] == "wallet":
                out[r[1]] = out.get(r[1], 0) + sign * int(r[2])
    return out


def unmasked(v, key: str | None = None):
    """`v` without the values each server makes for itself (common.NEW): new ids and the times of writes."""
    if isinstance(v, dict):
        return {k: unmasked(x, k) for k, x in v.items() if not (MASKED.fullmatch(k) and isinstance(x, str))}
    if isinstance(v, list):
        return [unmasked(x) for x in v]
    return v


def canon(v) -> str:
    return json.dumps(v, sort_keys=True, ensure_ascii=False)


def same_multiset(a: list, b: list) -> bool:
    return sorted(map(canon, a)) == sorted(map(canon, b))


def mark_of(req: dict) -> str:
    return f"W4A{req['meta']['seed']}"
