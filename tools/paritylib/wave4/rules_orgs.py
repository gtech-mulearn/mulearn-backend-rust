"""INTENDED rules for wave 4b's `og:` requests (the organisation leftovers), written from the 2026-12-25 4b run
(45c97ed, seeds 1 and 2). The merge, transfer and import rules are in `rules_orgs_writes`, the merge preview's
recomputation in `rules_orgs_merge`.

Read phase, checked against the seed rows (`seed_db`: Django's copy, the clean seed in a replay):
- `W4-ORG-6` a partner list without the right `protectionKey` is 403 with Django's text ("Invalid Key");
- `W3-ORG-20` a partner or public district list of a district name that does not exist lists nothing; Django
  listed the organisations of the type that have no district (recomputed; other areas' marked setup rows may be
  in it or not);
- `W3-ORG-17` the affiliation names are every affiliation by title, then id (recomputed), the rows Django's;
- `W3-ORG-18` the import template is for Admins: a learner who holds no Admins link gets 403;
- `W3-ORG-1`, `W3-ORG-2` the 20 method/path pairs Django routes and cannot serve (500) and the two karma creates
  (Django 400 on the empty body) answer 405, nothing else differs;
- `W3-ORG-3`, `W4-ORG-5`, `W4-ORG-8` the merge preview of seed organisations (`rules_orgs_merge.r_preview`).
Write phase (the alias twins no client calls; the setup's rows are gone at replay time, so these read the diffs):
- `W3-ORG-26`, `W3-ROL-23` (confidential notes) the alias writes of the table `AUDITED`, otherwise Django's rows;
- `W3-ORG-14` an affiliation edit that keeps its own (already saved) title saves, nothing written;
- `W3-ROL-3`, `W3-ORG-8` the affiliation an organisation of the setup uses is not deleted: 400 with the use
  count, nothing written.
"""

from __future__ import annotations

from ..core import sql
from ..wave3.rules_regions import path_query
from .orgs_left import NOWHERE, always_failing
from .rules_answers import NOT_ALLOWED, canon, delta, django_failed, envelope_only, general, ok, says, unchanged
from . import rules_orgs_merge, rules_orgs_writes

DENIED = "You do not have the required role to access this page."
REQUIRED = ["This field is required."]
# alias write -> (audit action, audited table)
AUDITED = {"affiliation create twin": ("ORG_CREATE", "org_affiliation"),
           "affiliation edit twin": ("ORG_UPDATE", "org_affiliation"),
           "affiliation delete twin": ("ORG_DELETE", "org_affiliation"),
           "org edit twin": ("ORG_UPDATE", "organization"), "org delete twin": ("ORG_DELETE", "organization"),
           "department create twin": ("ORG_CREATE", "department"),
           "department edit twin": ("ORG_UPDATE", "department"),
           "department delete twin": ("ORG_DELETE", "department")}
CODES = {"org_affiliation": "W3-ROL-23", "organization": "W3-ORG-26", "department": "W3-ORG-26"}


def short(req: dict) -> str:
    return req["name"].removeprefix("og:")


def seed_db(ctx: dict) -> str:
    """The copy a read-phase rule reads: before the writes both copies are the seed, and a replay's Django side is
    the clean seed (the Rust copy then still holds the rows of areas whose cleanup did not run)."""
    return ctx["args"].dj_db


def is_admin(db: str, user_id: str) -> bool:
    return bool(sql(db, """SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id
                           WHERE l.user_id = %s AND r.title = 'Admins' AND l.verified = 1""", user_id))


def r_partner_key(req, dj, rs, diffs, ctx):
    if short(req) not in ("partner wrong key", "partner empty key", "partner no key"):
        return None
    fine = (dj["status"] == 400 and says(rs, 403, "Invalid Key") and general(dj) == general(rs)
            and {d["path"] for d in diffs} <= {".status", ".statusCode"})
    return "W4-ORG-6: a refused key is 403, Django's text" if fine else None


def districtless(db: str, kinds: tuple[str, ...]) -> tuple[set[str], set[str]]:
    """Ids of the district-less organisations of these types: (the seed's own, every one including other areas'
    marked setup rows, which a live run's Django may or may not have seen)."""
    marks = ", ".join(["%s"] * len(kinds))
    rows = sql(db, f"SELECT id, title FROM organization WHERE district_id IS NULL AND org_type IN ({marks})", *kinds)
    return {i for i, t in rows if not str(t).startswith(("W4A", "W4B"))}, {i for i, _ in rows}


def r_unknown_district(req, dj, rs, diffs, ctx):
    name, db = short(req), seed_db(ctx)
    if name not in ("partner unknown district", "districts unknown") or ok(dj) is None or ok(rs) is None:
        return None
    if sql(db, "SELECT 1 FROM district WHERE name = %s", NOWHERE):
        return None
    if name == "partner unknown district":
        kinds, theirs, mine = ("Company",), ok(dj)["institutions"], ok(rs)["institutions"]
    else:
        kinds, theirs, mine = ("School", "College"), ok(dj), ok(rs)
    seed, every = districtless(db, kinds)
    ids = [r["id"] for r in theirs]
    fine = mine == [] and len(ids) == len(set(ids)) and seed <= set(ids) <= every
    return "W3-ORG-20: an unknown district lists nothing" if fine else None


def r_affiliation_names(req, dj, rs, diffs, ctx):
    if not short(req).startswith("affiliation names") or ok(dj) is None or ok(rs) is None:
        return None
    want = [{"id": i, "title": t} for i, t in sql(seed_db(ctx), "SELECT id, title FROM org_affiliation "
                                                                       "ORDER BY title, id")]
    fine = ok(rs) == want and sorted(map(canon, ok(dj))) == sorted(map(canon, want))
    return "W3-ORG-17: every affiliation by title, then id" if fine else None


def r_template_learner(req, dj, rs, diffs, ctx):
    if short(req) != "template learner" or dj["status"] != 200:
        return None
    body = dj["json"] or {}
    xlsx = "<xlsx>" in body or str(body.get("<non-json>", "")).startswith("PK")
    fine = xlsx and says(rs, 403, DENIED) and not is_admin(seed_db(ctx), req["meta"]["user"])
    return "W3-ORG-18: the template is for Admins" if fine else None


def r_not_allowed(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("og:405 ") or req["meta"].get("fx", {}).get("dept") is None:
        return None
    method, shape = short(req).removeprefix("405 ").split(" ", 1)
    pairs = always_failing(req["meta"]["fx"])
    if (method, req["path"].split("/organisation/", 1)[1], shape) not in pairs:
        return None
    if shape.startswith("karma-"):
        fields = {k: v for k, v in (dj["json"].get("message") or {}).items() if k != "general"}
        django = dj["status"] == 400 and general(dj) == [] and fields and all(v == REQUIRED for v in fields.values())
        code = "W3-ORG-2"
    else:
        django, code = django_failed(dj), "W3-ORG-1"
    fine = django and says(rs, 405, NOT_ALLOWED.format(method)) and envelope_only(diffs)
    return f"{code}: a pair Django cannot serve answers 405" if fine else None


def audit_step(change: dict, action: str, table: str) -> dict:
    """`change` without its one `system_action_log` step of `action` on `table` (the count n -> n + 1)."""
    added = [r for r in change["added"] if r[:3] == ["audit", action, table]]
    removed = [r for r in change["removed"] if r[:3] == ["audit", action, table]]
    before = int(removed[0][3]) if removed else 0
    if len(added) != 1 or len(removed) > 1 or int(added[0][3]) != before + 1:
        return {}
    return {k: [r for r in change[k] if r[:3] != ["audit", action, table]] for k in ("added", "removed")}


def same(a: dict, b: dict) -> bool:
    return all(sorted(map(canon, a.get(k, []))) == sorted(map(canon, b.get(k, []))) for k in ("added", "removed"))


def r_audited(req, dj, rs, diffs, ctx):
    if short(req) not in AUDITED or any(not d["path"].startswith("<rows:") for d in diffs):
        return None
    got = delta(diffs, "og")
    if got is None or ok(dj) is None or ok(rs) is None:
        return None
    action, table = AUDITED[short(req)]
    rest = audit_step(got[1], action, table)
    fine = bool(rest) and same(rest, got[0]) and (got[0]["added"] or got[0]["removed"])
    return CODES[table] if fine else None


def r_affiliation_rules(req, dj, rs, diffs, ctx):
    name, fx = short(req), req["meta"]["fx"]
    if name == "affiliation edit same title":
        title = req["body"]["title"]
        renamed = req["path"].rstrip("/").endswith(fx["aff"]["affren"]) and title.endswith(" og affren2")
        fine = (renamed and says(rs, 200, f"{title} Edited Successfully") and dj["status"] == 400
                and (dj["json"].get("message") or {}).get("title") == ["Affiliation already exist"]
                and delta(diffs, "og") is None)
        return "W3-ORG-14: keeping its own title saves" if fine else None
    if name == "affiliation delete used":
        aimed = req["path"].rstrip("/").endswith(fx["aff"]["affused"])
        text = "This affiliation is in use (organisations: 1) and cannot be deleted."
        fine = (aimed and ok(dj) is not None and says(rs, 400, text) and unchanged(diffs, "og")
                and envelope_only(diffs))
        return "W3-ROL-3, W3-ORG-8: in use, not deleted" if fine else None
    return None


RULES = (("W4-ORG-6", r_partner_key), ("W3-ORG-20", r_unknown_district), ("W3-ORG-17", r_affiliation_names),
         ("W3-ORG-18", r_template_learner), ("W3-ORG-1/2", r_not_allowed), ("W3-ORG-26", r_audited),
         ("W3-ORG-14/8", r_affiliation_rules)) + rules_orgs_merge.RULES + rules_orgs_writes.RULES
