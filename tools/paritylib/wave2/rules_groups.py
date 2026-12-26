"""Wave 2 interest-group rules: who sees which groups and whose emails (W2-IGA-49, Q15), cluster leads
reading their category's groups (Q3), refusals as 403 (W2-IGA-4), the active list's order (W2-IGA-51)
and the crossed join and leave routes (W2-IGA-14).

Each rule checks the data behind the difference: it asks the database who the caller is and what the
groups are, or asks Django the question whose answer Rust gives.
"""

from __future__ import annotations

import collections
import re

from ..core import call, canon, general, mint, norm, placeholders, rust_fold, sql
from ..wave1.oracle import is_error
from .groups import GROUP_CHECKS, IG
from .rules import NO_CHANGE, last, query, rows
from .rules_tasks import items, path_of

PEOPLE = ("leads", "mentors", "thinktank")
EVERYWHERE = {"Admins", "IG Lead"}
NO_VIEW = "You do not have permission to view this Interest Group"
# Django's 400 refusals that Rust answers with 403 (W2-IGA-4).
REFUSALS = {NO_VIEW, "You can only view your own IG requests", "You can only cancel your own IG requests.",
            "You do not have permission to update this Interest Group",
            "You do not have permission to manage this Interest Group"}
PAGE = re.compile(re.escape(IG) + r"/get/([^/]+)/")


def stripped(card: dict) -> dict:
    """The card without its people's emails (Django `_strip_emails`)."""
    out = dict(card)
    for key in PEOPLE:
        if isinstance(out.get(key), list):
            out[key] = [{k: v for k, v in e.items() if k != "email"} if isinstance(e, dict) else e
                        for e in out[key]]
    return out


def same(a, b) -> bool:
    return canon(norm(a)) == canon(norm(b))


def by_id(card: dict) -> dict:
    """The card with its partners by id and its mentors by μID: Django read both in no set order (W1-B40,
    W2-IGA-73)."""
    out = card
    if isinstance(card.get("community_partners"), list):
        out = {**out, "community_partners": sorted(card["community_partners"], key=lambda p: str(p.get("id")))}
    if isinstance(card.get("mentors"), list):
        out = {**out, "mentors": sorted(card["mentors"], key=lambda m: str(m.get("muid")) if isinstance(m, dict) else "")}
    return out


def shown_in_order(cards: list, key: str, field: str, got) -> bool:
    """Each card's `key` list names its `field` values in the order `got` ((group, value) rows) gives them."""
    order = collections.defaultdict(list)
    for ig, value in got:
        order[ig].append(value)
    for c in cards:
        shown = [x.get(field) for x in c.get(key) or [] if isinstance(x, dict)]
        if shown != [x for x in order[c["id"]] if x in set(shown)]:
            return False
    return True


def linked_in_order(ctx: dict, cards: list) -> bool:
    """Rust lists each group's partners (W1-B40) and mentors (W2-IGA-73) in the order they were linked."""
    ids = [c["id"] for c in cards if c.get("community_partners")]
    if ids and not shown_in_order(cards, "community_partners", "id", sql(
            ctx["args"].rs_db, f"""SELECT ig_id, community_partner_id FROM ig_community_partner_link
                                   WHERE ig_id IN ({placeholders(len(ids))}) ORDER BY created_at, id""", *ids)):
        return False
    ids = [c["id"] for c in cards if c.get("mentors")]
    return not ids or shown_in_order(cards, "mentors", "muid", sql(
        ctx["args"].rs_db, f"""SELECT l.ig_id, u.muid FROM user_ig_link l JOIN user u ON u.id = l.user_id
                               WHERE l.ig_id IN ({placeholders(len(ids))}) AND l.assignment_type = 'MENTOR'
                                 AND l.is_active = 1 ORDER BY l.created_at, l.id""", *ids))


def partners_sorted(v):
    """`v` with every card's partners by id, at any depth."""
    if isinstance(v, dict):
        out = {k: partners_sorted(x) for k, x in v.items()}
        return by_id(out)
    if isinstance(v, list):
        return [partners_sorted(x) for x in v]
    return v


def partner_cards(v, out: list | None = None) -> list[dict]:
    """Every card with partners, at any depth."""
    out = [] if out is None else out
    if isinstance(v, dict):
        if isinstance(v.get("id"), str) and isinstance(v.get("community_partners"), list):
            out.append(v)
        for x in v.values():
            partner_cards(x, out)
    elif isinstance(v, list):
        for x in v:
            partner_cards(x, out)
    return out


def r_partner_order(req, dj, rs, diffs, ctx):
    """W1-B40: an answer that differs only in the order of its groups' partners. Django read them in no
    set order; Rust lists them in the order they were linked."""
    if req["method"] != "GET" or dj["status"] != 200 or rs["status"] != 200 or not diffs:
        return None
    if not all(".community_partners[" in d["path"] for d in diffs):
        return None
    if same(partners_sorted(dj["json"]), partners_sorted(rs["json"])) and \
            linked_in_order(ctx, partner_cards(rs["json"])):
        return "partners in the order they were linked"
    return None


def titles(ctx: dict, user: str | None) -> set[str]:
    """The caller's verified, active, unrevoked role titles."""
    if user is None:
        return set()
    got = sql(ctx["args"].rs_db, """SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id
                                    WHERE l.user_id = %s AND l.verified = 1 AND l.is_active = 1
                                      AND l.revoked_at IS NULL""", user)
    return {r[0] for r in got}


def manages(roles: set[str], code: str) -> bool:
    return bool(roles & EVERYWHERE) or f"{code} IGLead" in roles


def group(ctx: dict, ig: str) -> tuple[str, str, str, str] | None:
    """(status, created_by, code, category) of a group."""
    got = sql(ctx["args"].rs_db, "SELECT status, created_by, code, category FROM interest_group WHERE id = %s", ig)
    return tuple(got[0]) if got else None


def r_list_scope(req, dj, rs, diffs, ctx):
    """W2-IGA-49: the admin list shows a group that is not active only to its managers and to whoever
    requested it, and its people's emails only to its managers; Django showed every group, with
    emails, to anyone logged in."""
    if req["method"] != "GET" or path_of(req) != f"{IG}/" or last(query(req), "scope") is not None:
        return None
    if dj["status"] != 200 or rs["status"] != 200 or not all(d["path"].startswith(".response.") for d in diffs):
        return None
    user, roles = req["meta"]["user"], titles(ctx, req["meta"]["user"])
    shown = items(dj)
    if dj["json"]["response"]["pagination"]["count"] != len(shown):
        return None  # a later page of Django's would hold rows the rule cannot see
    expected = []
    for card in shown:
        status, by, code, _ = group(ctx, card["id"])
        if roles & EVERYWHERE or status == "active" or by == user or f"{code} IGLead" in roles:
            expected.append(card if manages(roles, code) else stripped(card))
    if same([by_id(c) for c in expected], [by_id(c) for c in items(rs)]) and linked_in_order(ctx, items(rs)) \
            and rs["json"]["response"]["pagination"]["count"] == len(expected):
        return f"{len(expected)} of {len(shown)} group(s) shown"
    return None


def r_page_emails(req, dj, rs, diffs, ctx):
    """W2-IGA-49: a group's page shows its people's emails to its managers only."""
    m = PAGE.fullmatch(req["path"])
    if req["method"] != "GET" or not m or dj["status"] != 200 or rs["status"] != 200:
        return None
    _, _, code, _ = group(ctx, m.group(1))
    if manages(titles(ctx, req["meta"]["user"]), code):
        return None
    card = dj["json"]["response"]["interestGroup"]
    if same(stripped(card), rs["json"]["response"]["interestGroup"]):
        return "emails left out for a non-manager"
    return None


def r_cluster_page(req, dj, rs, diffs, ctx):
    """Q3: a cluster lead opens the pages of their category's groups; Django refused them. Rust shows
    what Django shows the Admin, without emails."""
    m = PAGE.fullmatch(req["path"])
    if req["method"] != "GET" or not m or not is_error(dj, 400, NO_VIEW) or rs["status"] != 200:
        return None
    _, _, _, category = group(ctx, m.group(1))
    if f"{category} clusteriglead" not in {t.lower() for t in titles(ctx, req["meta"]["user"])}:
        return None
    admin = req["meta"]["fx"]["admin"]
    dj_admin = call(ctx["args"].django, {**req, "token": mint(admin[0], admin[1])})
    if dj_admin["status"] == 200 and same(stripped(dj_admin["json"]["response"]["interestGroup"]),
                                           rs["json"]["response"]["interestGroup"]):
        return f"read by the {category} cluster lead"
    return None


def r_refusal(req, dj, rs, diffs, ctx):
    """W2-IGA-4: a refused group request is a 403 with Django's text; Django answered 400."""
    if not req["path"].startswith(f"{IG}/") or dj["status"] != 400 or len(general(dj)) != 1:
        return None
    text = general(dj)[0]
    if text in REFUSALS and is_error(rs, 403, text) and all(rows(diffs, c)[1] == NO_CHANGE for c in GROUP_CHECKS):
        return "refused with 403"
    return None


def active_cards(res: dict) -> list:
    r = res["json"].get("response") if isinstance(res["json"], dict) else None
    return r.get("interestGroup", []) if isinstance(r, dict) else []


def r_active_list(req, dj, rs, diffs, ctx):
    """W2-IGA-51 and Q15: the active list comes by name, then id (Django's had no order), and shows no
    emails to anyone (Django showed them to anyone logged in). Partners as W1-B40."""
    if req["method"] != "GET" or path_of(req) != f"{IG}/list/" or dj["status"] != 200 or rs["status"] != 200:
        return None
    a, b = active_cards(dj), active_cards(rs)
    if collections.Counter(canon(norm(by_id(stripped(x)))) for x in a) != \
            collections.Counter(canon(norm(by_id(x))) for x in b) or not linked_in_order(ctx, b):
        return None
    if b != sorted(b, key=lambda c: (rust_fold(str(c.get("name"))), str(c.get("id")))):
        return None
    return "same groups, by name, no emails"


def r_crossed(req, dj, rs, diffs, ctx):
    """W2-IGA-14: POST on `leave/` and DELETE on `join/` are 405 and change nothing; Django joined or
    left through the other route."""
    crossed = (req["method"] == "POST" and path_of(req).endswith("/leave/")) or \
              (req["method"] == "DELETE" and path_of(req).endswith("/join/"))
    if not crossed or not path_of(req).startswith(f"{IG}/") or rs["status"] != 405:
        return None
    if all(rows(diffs, c)[1] == NO_CHANGE for c in GROUP_CHECKS):
        return "405, nothing changed"
    return None


RULES = [("W2-IGA-49", r_list_scope), ("W2-IGA-49", r_page_emails), ("Q3", r_cluster_page),
         ("W2-IGA-4", r_refusal), ("W2-IGA-51", r_active_list), ("W2-IGA-14", r_crossed),
         ("W1-B40", r_partner_order)]
