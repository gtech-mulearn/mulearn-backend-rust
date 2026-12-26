"""Wave 5b rules: KKEM (`kk:`), the partner reads' and the refused bodies' rules (`i_rules_kkem` names them all in
its docstring): `W5-KKM-15/22`, `-16`, `-18`, `-19`, `-20` and `-22`.
"""

from __future__ import annotations

from ..core import placeholders, sql
from .i_rules_common import (body, django_failed, general, kcalls, links, ok_with, only_body, quiet, same_calls,
                             same_links, says)

NO_MATCH = "Oops! The username or password didn't match our records. Please double-check and try again."
NO_ACCOUNT = "Oops! We couldn't find that account. Please double-check your details and try again."
LOGGED_IN = "You have been logged in successfully"
REQUESTED = "We've set up your authorization! Please check your email for further instructions."
NO_ANSWER = "Could not get a valid response from KKEM."
INVALID = "The given token seems to be invalid do re-check and try again!"


def fx_of(req: dict) -> dict:
    return req["meta"]["fx"]


def ig_karma(db: str, user_id: str, approved_only: bool) -> list[dict]:
    """The member's IGs in link order (one entry per name) with their karma, all logs or approved ones."""
    names = [r[0] for r in sql(db, """SELECT g.name FROM user_ig_link l JOIN interest_group g ON g.id = l.ig_id
                                      WHERE l.user_id = %s ORDER BY l.id""", user_id)]
    approved = "AND k.appraiser_approved = 1" if approved_only else ""
    sums = {}
    for name, total in sql(db, f"""SELECT g.name, CAST(SUM(k.karma) AS SIGNED) FROM karma_activity_log k
                                   JOIN task_list t ON t.id = k.task_id JOIN interest_group g ON g.id = t.ig_id
                                   WHERE k.user_id = %s {approved} GROUP BY t.ig_id, g.name""", user_id):
        sums[name] = sums.get(name, 0) + int(total)
    seen, out = set(), []
    for name in names:
        if name not in seen:
            seen.add(name)
            out.append({"name": name, "karma": sums.get(name, 0)})
    return out


def groups(item: dict) -> dict:
    """A member's IGs as {name: karma}, whatever their order."""
    return {g["name"]: g["karma"] for g in item["interest_groups"]}


def r_individual_karma(req, dj, rs, diffs, ctx):
    who = {"kk:user m1": "m1", "kk:user m2": "m2"}.get(req["name"])
    if not who or dj["status"] != 200 or rs["status"] != 200:
        return None
    if not all(d["path"].startswith(".response.interest_groups[") for d in diffs):
        return None
    uid, db = fx_of(req)[who][0], ctx["args"].dj_db
    every, approved = ig_karma(db, uid, False), ig_karma(db, uid, True)
    mine = body(dj)["interest_groups"]
    fine = (groups(body(dj)) == {g["name"]: g["karma"] for g in every} and len(mine) == len(every)
            and body(rs)["interest_groups"] == approved)
    return "per-IG karma counts approved logs only; the IGs in link order" if fine else None


def r_odd_jsid(req, dj, rs, diffs, ctx):
    if req["name"] not in ("kk:users non-numeric jsid", "kk:user non-numeric jsid"):
        return None
    m3 = fx_of(req)["m3"][1]
    got = body(rs) if rs["status"] == 200 else None
    items = got if isinstance(got, list) else [got] if isinstance(got, dict) else []
    odd = [i for i in items if i.get("mu_id") == m3]
    fine = (django_failed(dj) and len(odd) == 1 and odd[0]["jsid"] is None
            and all(isinstance(i["jsid"], int) for i in items if i.get("mu_id") != m3)
            and same_links(diffs) and same_calls(diffs))
    return "a jsid that is not a number is null" if fine else None


def r_shapes(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("kk:")
    if name not in ("request form body", "request array body", "login array body") or not django_failed(dj):
        return None
    (d_rows, r_rows), (d_calls, r_calls) = links(diffs), kcalls(diffs)
    if not (quiet(d_rows) and quiet(d_calls) and quiet(r_calls) and only_body(diffs, "kk")):
        return None
    if name == "login array body":
        fine = says(rs, 400, NO_MATCH) and quiet(r_rows)
    elif name == "request array body":
        fine = rs["status"] == 400 and general(rs) and quiet(r_rows)
    else:
        fx = fx_of(req)
        from .i_rules_kkem import link_text
        fields = link_text(req, "t-extra")
        fine = ok_with(rs, REQUESTED) and r_rows == {
            "added": [["link", fx["x"][1], fields["jsid"][0], "0", fields["dwms_id"][0]]], "removed": []}
    return "form and array bodies get the envelope, never a 500" if fine else None


def r_login_needs_both(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("kk:")
    if name not in ("login empty", "login no password") or not says(rs, 400, NO_MATCH):
        return None
    if name == "login empty":
        fine = says(dj, 400, NO_ACCOUNT) and req["body"] == {}
    else:
        tokens = body(dj) or {}
        fine = ok_with(dj, LOGGED_IN) and "password" not in req["body"] and tokens.get("accessToken", "").startswith(
            "access-")
    fine = fine and same_links(diffs) and same_calls(diffs) and only_body(diffs)
    return "a login needs an identifier and a password before any call" if fine else None


def r_kkem_answers(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("kk:")
    if name not in ("details 93", "details 95", "request no dwms_id") or not django_failed(dj):
        return None
    if not (same_links(diffs) and same_calls(diffs) and only_body(diffs)):
        return None
    if name == "request no dwms_id":
        from .i_rules_kkem import link_text
        fine = says(rs, 400, INVALID) and "dwms_id" not in link_text(req, "no-dwms")
    else:
        fine = says(rs, 400, NO_ANSWER)
    return "KKEM's answers and the link fields are checked before use" if fine else None


def r_member_order(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("kk:users") or dj["status"] != 200 or rs["status"] != 200:
        return None
    a, b = body(dj), body(rs)
    if not (isinstance(a, list) and isinstance(b, list) and a != b and only_body(diffs)):
        return None
    key = lambda i: repr(sorted({**i, "interest_groups": sorted(groups(i).items())}.items()))  # noqa: E731
    db, muids = ctx["args"].dj_db, [i["mu_id"] for i in b]
    ids = {r[1]: r[0] for r in sql(db, f"SELECT id, muid FROM user WHERE muid IN ({placeholders(len(muids))})",
                                   *muids)} if muids else {}
    in_order = [ids.get(m) for m in muids] == sorted(ids.get(m) for m in muids)
    linked = all([g["name"] for g in i["interest_groups"]] == [g["name"] for g in ig_karma(db, ids[i["mu_id"]], True)]
                 for i in b if i["mu_id"] in ids)
    fine = sorted(map(key, a)) == sorted(map(key, b)) and len(ids) == len(b) and in_order and linked
    return "members in user id order, each member's IGs in link order" if fine else None


RULES = (("W5-KKM-15/22", r_individual_karma), ("W5-KKM-16", r_odd_jsid), ("W5-KKM-18", r_shapes),
         ("W5-KKM-19", r_login_needs_both), ("W5-KKM-20", r_kkem_answers), ("W5-KKM-22", r_member_order))
