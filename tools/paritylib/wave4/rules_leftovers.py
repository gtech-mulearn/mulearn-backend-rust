"""Wave 4d leftovers (`lf:`) rules for the profile and register routes; the spreadsheet and service rules are in
`rules_leftovers_sheets`, and `RULES` here holds both. Each explains a whole request; codes are the bug numbers of
`docs/modules/{profile,accounts}/README.md`, and `ADR-0013` the owner's plan for the two share routes Django
always failed on (ADR 0013, "Decision").

- `ADR-0013` `share_routes`: `r share mine *`: Django's bare 500 page (the view returns nothing without a uuid),
  Rust's `{is_public, profile_url}` of the caller, the flag recomputed from the copy (no settings row is
  private) and the link ending `/profile/<muid>`; `r share put other`: Django's 500, Rust's 403 "You can only
  change your own profile's sharing." and the target's settings row the same in both copies; `w share put own
  *`: Django's 500 and no change; Rust's toggle: a boolean sets the caller's `is_public` (the row's only change,
  from the seed's value) with the toggle's message, anything else DRF's "Must be a valid boolean." and no change.
- `B9` `share_qr`: `r share qr own *`: the caller's own QR is a PNG whatever the setting (Django: 400 "Private
  Profile" for a private row, 500 with none); `r share qr t_noset`, `r qrcode t_noset`: an active user with no
  settings row: Django's 500, Rust's 400 "Private Profile".
- `B10` `cards`: `rank/` and `permute/`. Rust's 400 "Private Profile" for an active user whose settings row is
  not public (or missing), where Django answered the card (or, for `rank/` of a user with no wallet, 500); with
  both cards, only `role`, `interest_groups` (`rank/`) or `college_name` (`permute/`) differ, recomputed: Rust's
  verified role titles oldest first (or `["Learner"]`) and active learner groups oldest first, Django's every
  role and group link in no set order; Rust's oldest College link, Django's first by id; Django's 500 for a
  user with no wallet against Rust's card with karma 0 and rank null (the README's B10).
- `W2-REG-11` `terms_get`: the caller's own terms not approved (checked in the copy): the same answer, Django
  400 and Rust 200.
- `W2-REG-1` `prefs_patch`: `PATCH user-preferences/`: Rust's 405; Django's 500 with a settings row, 400 "User
  settings not found" without one, 403 without a login (each checked); the caller's settings row the same in
  both copies.
- `W2-REG-17` `places_empty`: `user-state/` and `user-zone/` with no match: Django `{}`, Rust `[]`, the same
  message but the zone's "given state"; the message recomputed from the copy (setup_lf's places, gone after the
  run, from what it made: the empty country and the state with no zone).
- `W2-REG-13` `places_order`: the same states or zones, Rust's by name, then id, recomputed.
- `W2-REG-28` `email_limit` (confidential notes): `w email over the limit`: Rust's 429 throttle text; Django's
  answer is the copy's (the email is taken).
"""

from __future__ import annotations

import re
import urllib.parse

from ..core import sql
from .lf_register import places
from .rules_answers import body, django_failed, general, ok, says
from .rules_leftovers_sheets import RULES as SHEET_RULES, delta_of, guarded, is_500_page, one, short, under

P, R = "dashboard/profile/", "register/"
NOT_YOURS = "You can only change your own profile's sharing."
PRIVATE = "Private Profile"
PNG = "\ufffdPNG\r\n\x1a\n"  # the PNG signature as the harness keeps a binary body's first bytes
TOGGLED = {True: "Unleash your vibe, share your profile!", False: "Embrace privacy, safeguard your profile."}
THROTTLED = re.compile(r"Request was throttled\. Expected available in \d+ seconds\.")


def public(db: str, uid: str) -> bool | None:
    """The user's first settings row's `is_public`, None without a row."""
    v = one(db, "SELECT is_public FROM user_settings WHERE user_id = %s ORDER BY id LIMIT 1", uid)
    return None if v is None else v == "1"


def active_user(db: str, where: str, value: str) -> list[str] | None:
    """[id, muid, full_name] of the active user with `where` = value."""
    rows = sql(db, f"""SELECT u.id, u.muid, u.full_name FROM user u WHERE u.{where} = %s
                       AND COALESCE(u.suspended_at, u.suspended_by) IS NULL""", value)
    return rows[0] if rows else None


def settings_row(db: str, uid: str) -> list[list[str]]:
    return sql(db, "SELECT * FROM user_settings WHERE user_id = %s ORDER BY id", uid)


def share_routes(req, dj, rs, diffs, ctx):
    n, a, me = short(req), ctx["args"], req["meta"]["user"]
    if n.startswith("r share mine ") and me and is_500_page(dj):
        got, muid = ok(rs), one(a.rs_db, "SELECT muid FROM user WHERE id = %s", me)
        flag = public(a.rs_db, me) is True
        if (isinstance(got, dict) and set(got) == {"is_public", "profile_url"} and got["is_public"] is flag
                and general(rs) == [] and re.fullmatch(rf"https?://\S+/profile/{re.escape(muid or '?')}",
                                                       str(got["profile_url"]))):
            return f"no uuid: Django's 500, Rust the caller's flag ({flag}) and link"
        return None
    if req["method"] != "PUT" or not under(req, P + "share-user-profile/") or not django_failed(dj) or not me:
        return None
    uuid = (under(req, P + "share-user-profile/") or "").strip("/")
    if uuid != me:
        same = settings_row(a.rs_db, uuid) == settings_row(a.dj_db, uuid)
        return "another user's uuid: Django 500, Rust 403, no row changed" \
            if says(rs, 403, NOT_YOURS) and same and delta_of(diffs) is None else None
    value, fx = (req.get("body") or {}).get("is_public"), req["meta"]["fx"]
    row = next((r for r in fx["settings"] if r[0] == me), None)
    if row is None:
        return None
    muid = one(a.rs_db, "SELECT muid FROM user WHERE id = %s", me)
    if not isinstance(value, bool):
        refused = rs["status"] == 400 and (rs["json"].get("message") or {}) == {
            "general": [], "is_public": ["Must be a valid boolean."]}
        return "own uuid, not a boolean: Django 500, Rust DRF's 400, no change" \
            if refused and delta_of(diffs) is None else None
    old, new = ["settings", muid, row[1], row[2]], ["settings", muid, "1" if value else "0", row[2]]
    want = {"added": [], "removed": []} if old == new else {"added": [new], "removed": [old]}
    got = delta_of(diffs)
    if not says(rs, 200, TOGGLED[value]) or got is None or got[0] != {"added": [], "removed": []} or got[1] != want:
        return None
    return f"own uuid: Django 500, Rust the toggle (is_public {row[1]} -> {new[2]})"


def png(res: dict) -> bool:
    raw = res["json"].get("<non-json>") if isinstance(res["json"], dict) else None
    return res["status"] == 200 and isinstance(raw, str) and raw.startswith(PNG) and "IHDR" in raw[:40]


def share_qr(req, dj, rs, diffs, ctx):
    db, me = ctx["args"].rs_db, req["meta"]["user"]
    for route in ("share-user-profile/", "qrcode-get/"):
        uuid = (under(req, P + route) or "").strip("/")
        if req["method"] == "GET" and uuid:
            break
    else:
        return None
    if active_user(db, "id", uuid) is None:
        return None
    flag = public(db, uuid)
    if route == "share-user-profile/" and uuid == me and png(rs):
        if flag is None and django_failed(dj):
            return "own QR, no settings row: Django 500, Rust the PNG"
        if flag is False and says(dj, 400, PRIVATE):
            return "own QR, private: Django 400, Rust the PNG"
        return None
    if uuid != me and flag is None and django_failed(dj) and says(rs, 400, PRIVATE):
        return f"{route} of an active user with no settings row: Django 500, Rust private"
    return None


def roles_shown(db: str, uid: str) -> tuple[list[str], list[str]]:
    """(Rust's verified titles, oldest first, or ["Learner"]; Django's every link's title, sorted)."""
    links = sql(db, """SELECT r.title, l.verified FROM user_role_link l JOIN role r ON r.id = l.role_id
                            WHERE l.user_id = %s ORDER BY l.created_at, l.id""", uid)
    mine: list[str] = []
    for title, verified in links:
        if verified == "1" and title not in mine:
            mine.append(title)
    return mine or ["Learner"], sorted(t for t, _ in links) or ["Learner"]


def groups_shown(db: str, uid: str) -> tuple[list[str], list[str]]:
    """(Rust's active learner groups, oldest first; Django's every group link, sorted)."""
    links = sql(db, """SELECT g.name, l.is_active, l.assignment_type FROM user_ig_link l
                            JOIN interest_group g ON g.id = l.ig_id WHERE l.user_id = %s
                            ORDER BY l.created_at, l.id""", uid)
    return [n for n, act, kind in links if act == "1" and kind == "LEARNER"], sorted(n for n, _, _ in links)


def college(db: str, uid: str, order: str) -> str | None:
    return one(db, f"""SELECT o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                       WHERE l.user_id = %s AND o.org_type = 'College' ORDER BY {order} LIMIT 1""", uid)


def django_card(db: str, route: str, uid: str, card: dict) -> bool:
    """Django's card recomputed: every role and group link and the wallet's karma (`rank/`; its rank is not
    recomputed), or the domains and the first College link by id (`permute/`)."""
    if route == "permute/":
        domains = sorted(r[0] for r in sql(db, "SELECT domain_name FROM user_domains WHERE user_id = %s", uid))
        return set(card) == {"full_name", "user_domains", "college_name"} and sorted(card["user_domains"]) == domains \
            and card["college_name"] == college(db, uid, "l.id")
    karma = one(db, "SELECT CAST(karma AS SIGNED) FROM wallet WHERE user_id = %s", uid)
    return (set(card) == {"full_name", "role", "rank", "karma", "interest_groups"}
            and sorted(card["role"]) == roles_shown(db, uid)[1] and card["karma"] == (karma and int(karma))
            and sorted(card["interest_groups"]) == groups_shown(db, uid)[1])


def cards(req, dj, rs, diffs, ctx):
    a = ctx["args"]
    for route in ("rank/", "permute/"):
        muid = urllib.parse.unquote((under(req, P + route) or "").strip("/"))
        if req["method"] == "GET" and muid:
            break
    else:
        return None
    user = active_user(a.rs_db, "muid", muid)
    if user is None:
        return None
    uid, flag, mine, theirs = user[0], public(a.rs_db, user[0]), ok(rs), ok(dj)
    wallet = one(a.rs_db, "SELECT CAST(karma AS SIGNED) FROM wallet WHERE user_id = %s", uid)
    if says(rs, 400, PRIVATE):
        if flag is True:
            return None
        if isinstance(theirs, dict) and theirs.get("full_name") == user[2] and django_card(a.dj_db, route, uid, theirs):
            return f"{route} of a profile that is not public ({flag}): Django the card, Rust private"
        if route == "rank/" and wallet is None and django_failed(dj):
            return "rank/ of a profile that is not public, no wallet: Django 500, Rust private"
        return None
    if flag is not True or not isinstance(mine, dict):
        return None
    if route == "permute/":
        fine = (theirs is not None and all(d["path"] == ".response.college_name" for d in diffs)
                and mine.get("college_name") == college(a.rs_db, uid, "l.created_at, l.id")
                and theirs.get("college_name") == college(a.dj_db, uid, "l.id"))
        return "permute/: Rust's oldest College link, Django's first by id" if fine else None
    roles, groups = roles_shown(a.rs_db, uid), groups_shown(a.rs_db, uid)
    rust = mine.get("role") == roles[0] and mine.get("interest_groups") == groups[0]
    if theirs is not None:
        django = sorted(theirs.get("role") or []) == roles[1] and sorted(theirs.get("interest_groups") or []) == groups[1]
        listed = all(d["path"].startswith((".response.role", ".response.interest_groups")) for d in diffs)
        return "rank/: Rust's verified roles and active learner groups, oldest first; Django's every link" \
            if rust and django and listed else None
    fine = (django_failed(dj) and wallet is None and rust and mine.get("full_name") == user[2]
            and mine.get("karma") == 0 and mine.get("rank") is None)
    return "rank/ of a user with no wallet: Django 500, Rust karma 0 and no rank" if fine else None


def terms_get(req, dj, rs, diffs, ctx):
    muid = urllib.parse.unquote((under(req, P + "userterm-approved/") or "").strip("/"))
    me, db = req["meta"]["user"], ctx["args"].rs_db
    if req["method"] != "GET" or not muid or not me or one(db, "SELECT muid FROM user WHERE id = %s", me) != muid:
        return None
    approved = one(db, "SELECT is_userterms_approved FROM user_settings WHERE user_id = %s ORDER BY id LIMIT 1", me)
    same = body(dj) == body(rs) == {"message": "User terms are not approved."} and general(dj) == general(rs) == []
    if approved == "0" and same and dj["status"] == 400 and rs["status"] == 200:
        return "own terms not approved: Django 400, Rust 200, the same answer"
    return None


def prefs_patch(req, dj, rs, diffs, ctx):
    if req["method"] != "PATCH" or under(req, P + "user-preferences/") != "":
        return None
    if not (says(rs, 405, 'Method "PATCH" not allowed.') and rs["json"].get("statusCode") == 405):
        return None
    me, a = req["meta"]["user"], ctx["args"]
    if me is None:
        refused = dj["status"] == 403 and general(dj) == ["Invalid token header"]
    elif settings_row(a.rs_db, me) != settings_row(a.dj_db, me):
        return None
    else:
        refused = django_failed(dj) if settings_row(a.rs_db, me) else says(dj, 400, "User settings not found")
    return "PATCH user-preferences/: Rust 405, Django's refusal, no settings row changed" if refused else None


def lookup(req) -> tuple[str, str | None] | None:
    """('state'|'zone', the parent's name as sent, the last value) of a register place lookup."""
    for kind, route, param in (("state", "user-state/", "country"), ("zone", "user-zone/", "state")):
        rest = under(req, R + route)
        if rest is not None and req["method"] == "GET" and rest.split("?")[0] == "":
            values = urllib.parse.parse_qs(rest.partition("?")[2], keep_blank_values=True).get(param)
            return kind, values[-1] if values else None
    return None


def children(db: str, kind: str, name: str | None, seed: int) -> list[str] | None:
    """The names under the first parent named `name` (as MySQL compares names), by name and id; None when no
    parent has the name. setup_lf's places, gone from the copies after the run, are read from what it made."""
    parent, child = ("country", "state") if kind == "state" else ("state", "zone")
    if name is None:
        return None
    pid = one(db, f"SELECT id FROM {parent} WHERE name = %s ORDER BY id LIMIT 1", name)
    if pid is None:
        made = places(seed)
        return [] if name in ((made["empty"],) if kind == "state" else (made["state"],)) else None
    return [r[0] for r in sql(db, f"SELECT name FROM {child} WHERE {parent}_id = %s ORDER BY name, id", pid)]


EMPTY = {"state": ("No country data available", "No state data available for given country"),
         "zone": ("No state data available", "No zone data available for given state")}


def places_empty(req, dj, rs, diffs, ctx):
    got = lookup(req)
    if got is None or dj["status"] != 200 or rs["status"] != 200 or body(dj) != {} or body(rs) != []:
        return None
    kind, name = got
    found = children(ctx["args"].rs_db, kind, name, req["meta"]["seed"])
    if found:
        return None
    want = EMPTY[kind][0 if found is None else 1]
    theirs = want.replace("given state", "given country") if kind == "zone" else want
    if general(rs) == [want] and general(dj) == [theirs]:
        return f"{kind}s of {name!r}: none ({want}); Django {{}}, Rust []"
    return None


def places_order(req, dj, rs, diffs, ctx):
    got, mine, theirs = lookup(req), ok(rs), ok(dj)
    if got is None or not isinstance(mine, list) or not isinstance(theirs, list) or not mine:
        return None
    kind, name = got
    key = f"{kind}_name"
    found = children(ctx["args"].rs_db, kind, name, req["meta"]["seed"])
    if found and [r.get(key) for r in mine] == found and sorted(r.get(key) for r in theirs) == sorted(found) \
            and general(dj) == general(rs) and all(d["path"].startswith(".response[") for d in diffs):
        return f"the {len(found)} {kind}s of {name!r}, Rust's by name, then id"
    return None


def email_limit(req, dj, rs, diffs, ctx):
    if short(req) != "w email over the limit" or rs["status"] != 429 or not req.get("before"):
        return None
    email = (req.get("body") or {}).get("email")
    taken = isinstance(email, str) and one(ctx["args"].dj_db, "SELECT COUNT(*) FROM user WHERE email = %s", email) != "0"
    want = (["This email already exists"], {"value": True}) if taken else (["User email not exist"], {"value": False})
    if (general(dj), body(dj)) == want and dj["status"] == 200 and len(general(rs) or []) == 1 \
            and THROTTLED.fullmatch(general(rs)[0]):
        return "the client's check over the limit: Rust 429; Django's answer is the copy's"
    return None


RULES = guarded((("ADR-0013", share_routes), ("B9", share_qr), ("B10", cards), ("W2-REG-11", terms_get),
         ("W2-REG-1", prefs_patch), ("W2-REG-17", places_empty), ("W2-REG-13", places_order),
         ("W2-REG-28", email_limit)) + SHEET_RULES)
