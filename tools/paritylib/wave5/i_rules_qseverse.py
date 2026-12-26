"""Wave 5b rules: QSeverse (`qs:`), each checked against the copies and the calls the QSeverse fake recorded.

- `W5-QSV-1` `issue-vc/` needs a login and builds the credential on the server: Rust refuses an anonymous caller
  (its login refusal), an achievement the caller does not hold with `has_vc` (`template_id`), a DID the caller's own search does
  not give (`subject_info.did`) and a type outside Badge, Certificate and Recognition; `credential_info` may be left
  out. Every payload Rust sends is the one `expected` reads from the copy (the account's name and email, the
  achievement's name and description), after one search of the caller's own μID.
- `W5-QSV-2`, `W5-QSV-4` `connected-users/` and `qs-credentials/` need `achievement.manage`: Rust's login refusal or
  403 (the caller holds no role but Student or Mulearner and no capability).
  Rust keeps `qs-credentials/` five minutes (`CREDENTIALS_TTL`, the README's endpoint table): the same answer
  without a call, when Rust's last call for it was under five minutes before.
- `W5-QSV-3` `connected-users/search` needs a login and the caller's own μID: Rust's login refusal or 403.
- `W5-QSV-5` an achievement with an empty description issues with `""`, whatever the client sent.
"""

from __future__ import annotations

import json
import time
from urllib.parse import parse_qs, quote_plus, urlsplit

from ..core import sql
from ..upstream import PARTNER_CALLS, PARTNER_LOCK, QSEVERSE_KEY
from .i_rules_common import body, changes, only_body, quiet, refused_login, says

NOT_HELD = "You do not hold an achievement that issues this credential."
NOT_CONNECTED = "This DID is not connected to your account."
NOT_YOURS = "You can only look up your own connections."
PARTNER = {"error": "Partner service error. Please try again."}
JSON = "application/json"
FAKE = {"qs-credentials": ("/qs/api/user/credentials",
                           {"credentials": [{"id": "parity-c1", "name": "Parity Badge", "template_type": "badge"}]}),
        "connected-users": ("/qs/api/app/connected-users",
                            [{"did": "did:parity:all", "name": "Parity Someone", "email": "someone@parity.example"}])}


def fx_of(req: dict) -> dict:
    return req["meta"]["fx"]


def canon(payload: dict) -> str:
    return json.dumps(payload, sort_keys=True)


def search_call(muid: str) -> list[str]:
    return ["GET", f"/qs/api/app/connected-users/search?key=muid&value={quote_plus(muid)}", "True", JSON, "-"]


def issue_call(payload: dict) -> list[str]:
    return ["POST", "/qs/api/issue_vc_app", "True", JSON, canon({"api_key": True, **payload})]


def expected(db: str, req: dict) -> dict | None:
    """The payload Rust builds for the request (without `api_key`), from the copy: None when the caller holds no
    `has_vc` achievement with the template."""
    sent, uid = req["body"], req["meta"]["user"]
    user = sql(db, "SELECT full_name, email FROM user WHERE id = %s", uid)[0]
    held = sql(db, """SELECT a.name, a.description FROM user_achievements_log l JOIN achievement a
                      ON a.id = l.achievement_id WHERE l.user_id = %s AND a.has_vc = 1 AND a.template_id = %s
                      ORDER BY l.created_at, l.id""", uid, sent["template_id"])
    if not held:
        return None
    wanted = (sent.get("credential_info") or {}).get("name")
    name, description = next((h for h in held if h[0] == wanted), held[0])
    subject = sent["subject_info"]
    return {"subject_info": {"type": subject["type"], "did": subject["did"], "full_name": user[0], "email": user[1]},
            "credential_info": {"name": name, "description": description}, "template_id": sent["template_id"],
            "send_email": True}


def issued(res: dict, payload: dict) -> bool:
    """The fake's echo of an issued `payload` (its key the test key), as the answer."""
    return res["status"] == 200 and body(res) == {"message": "issued", "key_ok": True, "received": payload}


def client_payload(req: dict) -> dict:
    return {**req["body"], "send_email": True}


def django_issued(dj: dict, d_calls: dict, req: dict) -> bool:
    """Django's side of an issue request: one issue call with the client's body, and the fake's echo as its answer."""
    return issued(dj, client_payload(req)) and d_calls["added"] == [issue_call(client_payload(req))]


def r_issue(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("qs:")
    if not name.startswith("issue") or name in ("issue unknown field", "issue blank description"):
        return None
    if not only_body(diffs, "qs"):
        return None
    d_calls, r_calls = changes(diffs, "qs")
    if name == "issue anonymous":
        fine = refused_login(rs) and quiet(r_calls) and django_issued(dj, d_calls, req)
        return "issue-vc needs a login" if fine else None
    if name == "issue empty":
        want = {**(body(rs) or {}), "credential_info": ["This field is required."]}
        fine = (dj["status"] == 400 and rs["status"] == 400 and body(dj) == want and quiet(d_calls)
                and quiet(r_calls))
        return "credential_info is built on the server, so it may be left out" if fine else None
    if name == "issue bad type":
        fine = (rs["status"] == 400 and body(rs) == {"subject_info": {"type": ['"Medal" is not a valid choice.']}}
                and quiet(r_calls) and django_issued(dj, d_calls, req))
        return "a credential type is Badge, Certificate or Recognition" if fine else None
    payload = expected(ctx["args"].dj_db, req)
    if name in ("issue not held", "issue no credential"):
        fine = (payload is None and rs["status"] == 400 and body(rs) == {"template_id": [NOT_HELD]}
                and quiet(r_calls) and django_issued(dj, d_calls, req))
        return "the caller must hold an achievement that issues the credential" if fine else None
    own = search_call(req["meta"]["fx"]["h"][1])
    if payload is None:
        return None
    if name == "issue foreign did":
        fine = (rs["status"] == 400 and body(rs) == {"subject_info": {"did": [NOT_CONNECTED]}}
                and r_calls["added"] == [own] and django_issued(dj, d_calls, req))
        return "the DID must be one of the caller's own" if fine else None
    rust_calls = sorted([own, issue_call(payload)])
    if r_calls["added"] != rust_calls or r_calls["removed"]:
        return None
    if name in ("issue partner down", "issue partner page"):
        fine = (rs["status"] == 400 and body(rs) == PARTNER and dj["status"] == 400 and body(dj) == PARTNER
                and d_calls["added"] == [issue_call(client_payload(req))])
        return "the same partner fault, after Rust's search of the caller's own DIDs" if fine else None
    fine = issued(rs, payload) and django_issued(dj, d_calls, req)
    return "the credential is built from the account and the achievement" if fine else None


def r_blank_description(req, dj, rs, diffs, ctx):
    if req["name"] != "qs:issue blank description" or not only_body(diffs, "qs"):
        return None
    d_calls, r_calls = changes(diffs, "qs")
    payload = expected(ctx["args"].dj_db, req)
    fine = (payload is not None and payload["credential_info"]["description"] == ""
            and req["body"]["credential_info"]["description"] != "" and issued(rs, payload)
            and sorted(r_calls["added"]) == sorted([search_call(fx_of(req)["h"][1]), issue_call(payload)])
            and django_issued(dj, d_calls, req))
    return "an achievement without a description issues with an empty one" if fine else None


def learner_only(db: str, user_id: str) -> bool:
    """The caller holds no role but Student or Mulearner, and no capability."""
    roles = sql(db, """SELECT COUNT(*) FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                       WHERE rl.user_id = %s AND r.title NOT IN ('Student', 'Mulearner')""", user_id)
    grants = sql(db, "SELECT COUNT(*) FROM dynamic_user WHERE user_id = %s", user_id)
    return roles == [["0"]] and grants == [["0"]]


def kept(path: str) -> bool:
    """Rust's last call for `path`, with the test key, was under five minutes ago (`CREDENTIALS_TTL`)."""
    with PARTNER_LOCK:
        at = [c["at"] for c in PARTNER_CALLS if c["side"] == "rs" and c["path"] == path
              and c["auth"] == f"ApiKey {QSEVERSE_KEY}"]
    return bool(at) and time.monotonic() - at[-1] < 300


def manage_rule(route: str):
    def rule(req, dj, rs, diffs, ctx):
        if not req["name"].startswith(f"qs:{route} ") or not only_body(diffs, "qs"):
            return None
        d_calls, r_calls = changes(diffs, "qs")
        path, answer = FAKE[route]
        django = dj["status"] == 200 and body(dj) == answer and d_calls["added"] == [["GET", path, "True", JSON, "-"]]
        uid = req["meta"]["user"]
        if req["name"] in (f"qs:{route} admin", f"qs:{route} admin again"):
            fine = (route == "qs-credentials" and django and rs["status"] == 200 and body(rs) == answer
                    and quiet(r_calls) and kept(path))
            return "qs-credentials/ is kept five minutes" if fine else None
        if req["name"] not in (f"qs:{route} anonymous", f"qs:{route} learner"):
            return None
        rust = refused_login(rs) if uid is None else (rs["status"] == 403 and learner_only(ctx["args"].dj_db, uid))
        fine = rust and quiet(r_calls) and django
        return f"{route}/ needs achievement.manage" if fine else None
    return rule


def r_own_search(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("qs:")
    if name not in ("search anonymous no key", "search anonymous", "search other", "search by email"):
        return None
    if not only_body(diffs, "qs"):
        return None
    d_calls, r_calls = changes(diffs, "qs")
    q = {k: v[-1] for k, v in parse_qs(urlsplit(req["path"]).query).items()}
    if name == "search anonymous no key":
        fine = refused_login(rs) and dj["status"] == 400 and body(dj) == {"error": "Missing 'key' or 'value'"}
        return "the search needs a login" if fine and quiet(d_calls) and quiet(r_calls) else None
    rust = refused_login(rs) if name == "search anonymous" else says(rs, 403, NOT_YOURS)
    if req["meta"]["user"]:
        own = sql(ctx["args"].dj_db, "SELECT muid FROM user WHERE id = %s", req["meta"]["user"])[0][0]
        rust = rust and (q.get("key"), q.get("value")) != ("muid", own)
    v = q.get("value", "")
    sent = [["GET", f"/qs/api/app/connected-users/search?key={quote_plus(q['key'])}&value={quote_plus(v)}",
             "True", JSON, "-"]]
    fine = (rust and quiet(r_calls) and dj["status"] == 200 and body(dj) == {
        "dids": [f"did:parity:{v}:1", f"did:parity:{v}:2"]} and d_calls["added"] == sent)
    return "the search needs a login and the caller's own μID" if fine else None


RULES = (("W5-QSV-1", r_issue), ("W5-QSV-5", r_blank_description), ("W5-QSV-2", manage_rule("connected-users")),
         ("W5-QSV-4", manage_rule("qs-credentials")), ("W5-QSV-3", r_own_search))
