"""Rule helpers the KKEM and QSeverse rules share: the row and call changes of a request, the refusals Rust's
login extractor and limits send, and the texts of both servers' answers.

The rules read Django's copy (a corrupted Rust copy, the harness self-test, must not lend its own data to the rule
that would excuse it); only the link Rust itself wrote on a login is read from Rust's copy.
"""

from __future__ import annotations

from ..wave4.rules_answers import body, delta, django_failed, envelope_only, general, says  # noqa: F401

NONE = {"added": [], "removed": []}


def changes(diffs: list[dict], check: str) -> tuple[dict, dict]:
    """(Django's, Rust's) change of `check`; both empty when the two servers changed it alike, or not at all."""
    got = delta(diffs, check)
    return got if got is not None else (NONE, NONE)


def kind(change: dict, name: str, keep: bool) -> dict:
    """The rows of a change whose first column is `name` (without it), or (`keep` False) every other row."""
    if keep:
        return {k: [r[1:] for r in change[k] if r[0] == name] for k in ("added", "removed")}
    return {k: [r for r in change[k] if r[0] != name] for k in ("added", "removed")}


def links(diffs: list[dict]) -> tuple[dict, dict]:
    """(Django's, Rust's) change of KKEM's link rows (the DWMS links and the run's other links)."""
    d, r = changes(diffs, "kk")
    return kind(d, "call", False), kind(r, "call", False)


def kcalls(diffs: list[dict]) -> tuple[dict, dict]:
    """(Django's, Rust's) calls to the KKEM fake: [method, path, key ok, content type, body]."""
    d, r = changes(diffs, "kk")
    return kind(d, "call", True), kind(r, "call", True)


def same_links(diffs: list[dict]) -> bool:
    d, r = links(diffs)
    return d == r


def same_calls(diffs: list[dict]) -> bool:
    d, r = kcalls(diffs)
    return d == r


def same(diffs: list[dict], check: str) -> bool:
    """Both servers changed `check` alike (or not at all)."""
    return delta(diffs, check) is None


def quiet(change: dict) -> bool:
    return not change["added"] and not change["removed"]


def refused_login(rs: dict) -> bool:
    """Rust's answer to a request without a login: the login extractor's 403 "Invalid token header" (statusCode
    1000) for no header, 401 in the envelope for a token it refuses."""
    got = rs["json"] if isinstance(rs["json"], dict) else {}
    if rs["status"] == 403:
        return got.get("statusCode") == 1000 and general(rs) == ["Invalid token header"]
    return rs["status"] == 401 and got.get("hasError") is True


def limited(rs: dict) -> bool:
    """Rust's answer past a limit: 429 in the envelope."""
    return rs["status"] == 429 and isinstance(rs["json"], dict) and rs["json"].get("hasError") is True


def ok_with(res: dict, text: str) -> bool:
    """A 200 whose only general message is `text`."""
    return says(res, 200, text)


def only_body(diffs: list[dict], *checks: str) -> bool:
    """The diffs are the answer's (status and envelope) and the row checks named."""
    rows = [d for d in diffs if d["path"].startswith("<rows:")]
    return envelope_only(diffs) and all(d["path"] in {f"<rows:{c}>" for c in checks} for d in rows)
