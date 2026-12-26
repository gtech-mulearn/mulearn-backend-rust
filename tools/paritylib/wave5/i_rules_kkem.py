"""Wave 5b rules: KKEM (`kk:`), each checked against the copies and the calls the KKEM fake recorded.

- `W5-KKM-1` `authorization/` needs a login (Rust's 403 "Invalid token header") and the caller's own account (403
  "You can only connect your own μLearn account."), with a per-user limit (429); Rust links nothing otherwise.
- `W5-KKM-3` a link with a jsid that is not all digits, with a repeated or an unknown key, or without a jsid: Rust's
  400 "The given token…" and no call.
- `W5-KKM-4` Rust writes KKEM's body with serde: a jsid with leading zeros is the number; the link reads' per-client
  limit (Rust's 429 for the 31st read of one client).
- `W5-KKM-6` the partner key is compared byte for byte.
- `W5-KKM-8`, `W5-KKM-9` the pairs that always failed on Django (its 500) answer 405, nothing changed.
- `W5-KKM-10` a link on login works on Rust (Django refused the `password` field): Rust's answer, link row and KKEM
  call are the ones its link data and the account call for (`login_link`).
- `W5-KKM-12` a re-link writes the new `dwms_id`: the rows differ in `additional_field` only.
- `W5-KKM-13` a jsid another user holds, asked for by a user with an unverified link: Django's 500, Rust's 400.
- `W5-KKM-14` a `from_datetime` Python's strptime refuses: Django's 500, Rust's 400 "Invalid datetime format".
- `W5-KKM-15/22` `users/<muid>/` counts approved karma only: each IG's karma read from the copy, all logs (Django)
  and approved ones (Rust); Rust lists the IGs in link order (`user_ig_link.id`), Django in MySQL's (no ORDER BY).
- `W5-KKM-16` a jsid that is not a number is `null` on Rust; Django's read failed (500).
- `W5-KKM-18` form and array bodies: Django's 500; Rust's 400 for an array, and a form read as JSON would be.
- `W5-KKM-19` a login without an identifier and a password is refused before any call.
- `W5-KKM-20` KKEM's answer without `request_status` or `data`, or a link without `dwms_id`: Django's 500, Rust's 400.
- `W5-KKM-22` the member list is ordered by user id and each member's IGs by link: the same members and IGs, in
  Rust's order (read from the copy); Django's follows MySQL's plan (no ORDER BY).
"""

from __future__ import annotations

import json
from datetime import datetime
from urllib.parse import parse_qs, urlsplit

from ..core import sql
from .i_common import TOKEN
from .i_rules_common import (body, django_failed, general, kcalls, limited, links, ok_with, only_body, quiet,
                             refused_login, same_calls, same_links, says)
from .i_rules_kkem_more import RULES as MORE

INVALID = "The given token seems to be invalid do re-check and try again!"
REQUESTED = "We've set up your authorization! Please check your email for further instructions."
NOT_YOURS = "You can only connect your own μLearn account."
LINKED = "Successfully connected your KKEM & μLearn accounts!"
NO_MATCH = "Oops! The username or password didn't match our records. Please double-check and try again."
NO_ACCOUNT = "Oops! We couldn't find that account. Please double-check your details and try again."
LOGGED_IN = "You have been logged in successfully"
UNREADABLE = "KKEM could not read the body"
NOT_ALLOWED = 'Method "{}" not allowed.'
# Rust's text for each link login it refuses (W5-KKM-10), and whether it called KKEM first.
LOGIN_REFUSALS = {"other jsid": ("Your μLearn account is already connected to a KKEM account", False),
                  "kkem refuses": ("Invalid jsid", True), "kkem page": ("Could not reach KKEM. Please try again.", True),
                  "kkem no status": ("Could not get a valid response from KKEM.", True),
                  "jsid taken": ("This KKEM account is already connected to another user", False),
                  "no dwms_id": (INVALID, False), "bad param": (INVALID, False)}


def fx_of(req: dict) -> dict:
    return req["meta"]["fx"]


def link_text(req: dict, name: str) -> dict:
    """The fields of the area's link `name`, as Django's `parse_qs` reads them (from the plain text the fixture
    sealed, recomputed here from the request's own fixture)."""
    from .i_kkem import plains
    return parse_qs(plains(fx_of(req), req["meta"]["seed"])[name])


def unknown_password(dj: dict) -> bool:
    """Django's refusal of a link login: the strict serializer refuses `password`."""
    return dj["status"] == 400 and general(dj) == [{"password": ["Unknown field."]}]


def r_request_login(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("kk:")
    if name not in ("request anonymous", "request other account", "request past the limit"):
        return None
    fx, (d, r) = fx_of(req), links(diffs)
    if not (quiet(r) and same_calls(diffs) and only_body(diffs, "kk")):
        return None
    if name == "request past the limit":
        fine = limited(rs) and says(dj, 400, {"link_note": ["Unknown field."]}) and quiet(d)
        return "Rust's per-user limit on link requests" if fine else None
    who, link = ("z", "z") if name == "request anonymous" else ("o", "o")
    fields = link_text(req, link)
    want = [["link", fx[who][1], fields["jsid"][0], "0", fields["dwms_id"][0]]]
    rust = refused_login(rs) if who == "z" else says(rs, 403, NOT_YOURS)
    fine = rust and ok_with(dj, REQUESTED) and d["added"] == want and not d["removed"]
    return "a link request needs a login and the caller's own account" if fine else None


def r_strict_link(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("kk:")
    links = {"status letters": "letters", "status twice": "twice", "status unknown": "unknown",
             "status no-jsid": "no-jsid", "details letters": "letters"}
    if name not in links or not says(rs, 400, INVALID):
        return None
    fields = link_text(req, links[name])
    jsid = fields.get("jsid", [""])[0]
    strict = not jsid.isdigit() or len(fields.get("jsid", [])) > 1 or set(fields) - {"jsid", "dwms_id", "mu_id"}
    d_calls, r_calls = kcalls(diffs)
    if not strict or not quiet(r_calls) or not same_links(diffs):
        return None
    if name.startswith("status"):
        fine = dj["status"] == 200 and body(dj) == {"muid": fields.get("mu_id", [None])[0]} and quiet(d_calls)
    else:
        sent = [c[4] for c in d_calls["added"]]
        fine = says(dj, 400, UNREADABLE) and sent == [f'{{"job_seeker_id": {jsid}}}']
    return "a link must hold one all-digit jsid and only KKEM's keys" if fine else None


def r_link_reads(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("kk:")
    if name == "status past the limit":
        fine = limited(rs) and dj["status"] == 200 and body(dj) == {"muid": "kkem-known@mulearn"} and same_links(diffs)
        return "Rust's per-client limit on the link reads" if fine else None
    if name != "details zeros":
        return None
    digits = link_text(req, "zeros")["jsid"][0]
    number = int(digits)
    d_calls, r_calls = kcalls(diffs)
    want_dj = [["POST", "/kkem/MuLearn/api/jobseeker-details", "True", "-", f'{{"job_seeker_id": {digits}}}']]
    want_rs = [["POST", "/kkem/MuLearn/api/jobseeker-details", "True", "-", f'{{"job_seeker_id": {number}}}']]
    data = body(rs) or {}
    fine = (digits.startswith("0") and says(dj, 400, UNREADABLE) and rs["status"] == 200
            and data.get("job_seeker_id") == number and data.get("asked") == want_rs[0][4]
            and d_calls["added"] == want_dj and r_calls["added"] == want_rs and same_links(diffs))
    return "KKEM's body is built with serde (the jsid as a number)" if fine else None


def r_key_bytes(req, dj, rs, diffs, ctx):
    if req["name"] != "kk:users key in capitals":
        return None
    stored = sql(ctx["args"].dj_db, "SELECT COUNT(*) FROM integration WHERE id = %s AND BINARY token = %s",
                 fx_of(req)["dwms"], TOKEN)
    fine = (req["token"] == TOKEN.upper() != TOKEN and stored == [["1"]] and dj["status"] == 200
            and says(rs, 400, "Invalid Authorization header") and same_links(diffs) and same_calls(diffs))
    return "the partner key is compared byte for byte" if fine else None


def r_unserved(req, dj, rs, diffs, ctx):
    codes = {"kk:405 POST authorization/<token>/": "W5-KKM-8", "kk:405 PATCH authorization/": "W5-KKM-8",
             "kk:405 PATCH authorization/<token>/": "W5-KKM-9"}
    if req["name"] not in codes:
        return None
    fine = (django_failed(dj) and says(rs, 405, NOT_ALLOWED.format(req["method"])) and only_body(diffs))
    return f"{codes[req['name']]}: a pair Django always failed on answers 405" if fine else None


def login_link(req: dict, rs: dict, r_rows: dict, r_calls: dict, ctx: dict) -> bool:
    """Rust's answer, link row and KKEM call for one link login (W5-KKM-10)."""
    name, fx = req["name"].removeprefix("kk:login link").strip(), fx_of(req)
    if name in LOGIN_REFUSALS:
        text, called = LOGIN_REFUSALS[name]
        n = len(r_calls["added"])
        return says(rs, 400, text) and quiet(r_rows) and n == (1 if called else 0) and not r_calls["removed"]
    b = sql(ctx["args"].dj_db, "SELECT muid, email, full_name FROM user WHERE id = %s", fx["b"][0])[0]
    fields = link_text(req, "b")
    link = sql(ctx["args"].rs_db, """SELECT id FROM integration_authorization WHERE user_id = %s
                                     AND integration_id = %s AND integration_value = %s AND verified = 1""",
               fx["b"][0], fx["dwms"], fields["jsid"][0])
    answer = body(rs) or {}
    want = {"email": b[1], "full_name": b[2], "muid": b[0], "link_id": link[0][0] if link else None, "verified": True}
    if not (ok_with(rs, LINKED) and link and answer.get("data") == want
            and answer.get("accessToken") == f"access-{b[0].removesuffix('@mulearn')}"):
        return False
    if name == "again":
        return quiet(r_rows) and quiet(r_calls)
    sent = json.dumps({"mu_id": b[0], "jsid": int(fields["jsid"][0]), "email_id": b[1]})
    return (r_rows["added"] == [["link", b[0], fields["jsid"][0], "1", fields["dwms_id"][0]]]
            and r_calls["added"] == [["POST", "/kkem/MuLearn/api/update/muLearnId", "True", "-", sent]])


def r_login_links(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("kk:login link"):
        return None
    (d_rows, r_rows), (d_calls, r_calls) = links(diffs), kcalls(diffs)
    fine = (unknown_password(dj) and quiet(d_rows) and quiet(d_calls) and only_body(diffs, "kk")
            and login_link(req, rs, r_rows, r_calls, ctx))
    return "a link on login works (Django refused the password field)" if fine else None


def r_relink(req, dj, rs, diffs, ctx):
    if req["name"] != "kk:request new link":
        return None
    (d, r), fx = links(diffs), fx_of(req)
    one, two = link_text(req, "a1"), link_text(req, "a2")
    old = ["link", fx["a"][1], one["jsid"][0], "0", one["dwms_id"][0]]
    fine = (ok_with(dj, REQUESTED) and ok_with(rs, REQUESTED) and same_calls(diffs) and only_body(diffs, "kk")
            and d == {"added": [old[:2] + [two["jsid"][0], "0", one["dwms_id"][0]]], "removed": [old]}
            and r == {"added": [old[:2] + [two["jsid"][0], "0", two["dwms_id"][0]]], "removed": [old]})
    return "a re-link writes the new dwms_id" if fine else None


def r_taken_500(req, dj, rs, diffs, ctx):
    if req["name"] != "kk:request jsid taken":
        return None
    fine = (django_failed(dj) and says(rs, 400, "This KKEM account is already connected to another user")
            and same_links(diffs) and same_calls(diffs) and only_body(diffs))
    return "a jsid another user holds is a 400" if fine else None


def r_bad_since(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("kk:users since"):
        return None
    given = parse_qs(urlsplit(req["path"]).query, keep_blank_values=True).get("from_datetime", [""])[-1]
    try:
        datetime.strptime(given, "%Y-%m-%dT%H:%M:%S")
        return None
    except ValueError:
        pass
    fine = django_failed(dj) and says(rs, 400, "Invalid datetime format") and only_body(diffs)
    return "a bad from_datetime is a 400" if fine else None


RULES = (("W5-KKM-1", r_request_login), ("W5-KKM-3", r_strict_link), ("W5-KKM-4", r_link_reads),
         ("W5-KKM-6", r_key_bytes), ("W5-KKM-8/9", r_unserved), ("W5-KKM-10", r_login_links),
         ("W5-KKM-12", r_relink), ("W5-KKM-13", r_taken_500), ("W5-KKM-14", r_bad_since)) + MORE
