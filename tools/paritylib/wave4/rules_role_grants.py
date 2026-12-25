"""INTENDED rules for wave 4c's `rg:` requests (role grants: `user-role/`, `bulk-assign/`, `bulk-assign-excel/`).

Each rule explains the WHOLE request and checks the data behind the answer (docs/adr/0009); the code is the bug
number. A grant or removal is explained only when Rust's `rg` row change is Django's plus exactly the rows the
numbers below name (minus the rows they say Django wrote and Rust does not), and its Discord messages are Django's
changed exactly as they say. `W3-ROL-23` (by number only) is Rust's one `system_action_log` row per grant or
removal of the requested role (`ROLE_LINK_VERIFY`, `ROLE_LINK_DELETE`; a Mentor grant also `MENTOR_VERIFY`).
- `W3-ROL-23` a plain, Mentor (IG or company tier) or bulk grant: that row only (one per user granted).
- `W3-ROL-23-W4-INT-10` an Intern or Intern Lead grant: that row, and one `bulk-role update` per intern link the
  grant added, besides Django's `user-role update`.
- `W3-ROL-23-W4-MEN-8` (by number only) a campus Mentor grant: that row, and Django's `uol` row of the
  organisation in the body, which Rust does not write.
- `W3-ROL-23-W4-COM-3-W4-COM-10` a Company grant through the company lifecycle: that row, `COMPANY_VERIFY` and the
  "Company Verified" notice from the system user; the company's organisation is set (W4-COM-3) and coded with 12
  hex digits; each server links the owner to its own new organisation.
- `W3-ROL-23-W3-ROL-12` removing a plain, Intern or Intern Lead role: that row, and one `bulk-role delete` per link
  the removal took instead of Django's `user-role delete None`.
- `W3-ROL-23-W3-ROL-25-W3-ROL-12-D-Q2` removing Mentor: that row, the approved applications GRANT_REVOKED (Django:
  REJECTED) with `MENTOR_REVOKE` each, `bulk-role delete Mentor` and one `user-role update` (D-Q2).
- `W3-ROL-23-W4-COM-10-W3-ROL-12` removing Company: that row, `COMPANY_DEACTIVATED`, the "Company Deactivated"
  notice and `bulk-role delete Company`.
- `W3-ROL-2` an unknown user or role (checked in the copy) is Rust's 400 "No user with this id." or "Role not
  found." (Django: 500, or a field error for the bulk path); nothing changes.
- `W3-ROL-8` a plain bulk grant with unknown ids names them all ("Not found: ..."); nothing changes.
- `W3-ROL-10-W3-ROL-11` the sheet import: the same `Success` and `Failed` entries in Rust's order, plus
  `success_count`, `error_count` and `errors`; rows as `W3-ROL-23` (one per role link added), the Mentor rows of
  the mentors module (W3-ROL-9) and, for those people, `user-role update` (D-Q2) instead of Django's `bulk-role
  update Mentor`. A replay holds only 20 diffs (no row change for the big sheet), so that one is explained in a
  live run only.
"""

from __future__ import annotations

import collections
import re

from ..core import sql
from .rules_answers import body, django_failed, envelope_only, general, ok, same_multiset, says

SEP = "<|=|>"
SYSTEM = "00000000-0000-4000-8000-000000000001"  # the system user that signs lifecycle notices
MEMBER_TITLES = ("Intern", "Intern Lead")
MENTOR_ROWS = ("app", "um", "grant", "uil")  # what the mentors module writes for a grant (mentors_apps.PEOPLE_ROWS)
HEX12 = re.compile(r"[0-9a-f]{12}")


def title_of(req: dict, role_id: str | None) -> str | None:
    """The fixture title of `role_id` (`Plain` for the seed's plain role)."""
    return next((t for t, i in req["meta"]["fx"]["roles"].items() if i == role_id), None)


def sal(actor: str, action: str, subject: str, entity: str) -> list[str]:
    return ["sal", actor, f"{action}|{subject}|{entity}|-"]


def parts(row: list) -> list[str]:
    return row[2].split("|")


def rows_delta(diffs: list[dict]) -> tuple[dict, dict] | None:
    return next(((d["dj"], d["rs"]) for d in diffs if d["path"] == "<rows:rg>"), None)


def discord(diffs: list[dict]) -> tuple[list, list] | None:
    return next(((d["dj"], d["rs"]) for d in diffs if d["path"] == "<discord>"), None)


def bag(rows) -> collections.Counter:
    return collections.Counter(tuple(r) for r in rows)


def plus(got: tuple[dict, dict], rs_add=(), dj_add=(), rs_drop=(), dj_drop=()) -> bool:
    """Rust's change is Django's with `rs_add`/`rs_drop` more and `dj_add`/`dj_drop` (Django's own) less."""
    dch, rch = got
    return (bag(rch["added"]) + bag(dj_add) == bag(dch["added"]) + bag(rs_add)
            and bag(rch["removed"]) + bag(dj_drop) == bag(dch["removed"]) + bag(rs_drop))


def links(change: dict, key: str, user: str | None = None) -> list[tuple[str, str]]:
    """(user, title) of the role links in `change[key]` (of `user` only, if given)."""
    return [(r[1], parts(r)[0]) for r in change[key] if r[0] == "role" and user in (None, r[1])]


def answered(dj: dict, rs: dict, diffs: list[dict]) -> bool:
    """Both 200, the same answer: only rows and Discord differ."""
    return ok(dj) is not None and ok(rs) is not None and all(d["path"].startswith("<") for d in diffs)


def jbody(req: dict) -> dict:
    """The JSON body (a multipart body is bytes)."""
    return req["body"] if isinstance(req.get("body"), dict) else {}


def single(req: dict, method: str) -> tuple[str, str, str] | None:
    """(actor, user, title) of a `user-role/` request with `method`."""
    b = jbody(req)
    if req["method"] != method or not req["path"].endswith("/roles/user-role/") or "user_id" not in b:
        return None
    t = title_of(req, b.get("role_id"))
    return (req["meta"]["user"], b["user_id"], t) if t else None


# ---------------------------------------------------------------------------------------------------- grants

def grant_rows(req, diffs, u: str, title: str) -> tuple[list, list] | None:
    """The rows Rust alone writes (and Django alone writes) for one grant, from its row change; None if the
    change is not a grant's."""
    got, actor, b = rows_delta(diffs), req["meta"]["user"], req["body"]
    if got is None:
        return None
    rs_add, dj_add = [sal(actor, "ROLE_LINK_VERIFY", u, "user_role_link")], []
    if title == "Mentor":
        rs_add.append(sal(actor, "MENTOR_VERIFY", u, "mentor_application"))
        if b.get("mentor_tier") == "CAMPUS_MENTOR":
            dj_add.append(["uol", u, f"{b.get('org_id')}|1"])
    return rs_add, dj_add


def company_rows(req, got, u: str) -> tuple[list, list, list] | None:
    """A new company's rows: (Rust alone, Django alone) with the lifecycle's audit and notice, the organisation
    set and coded, and each server's own organisation link."""
    dch, rch = got
    name = req["body"].get("company_name")
    rc = [r for r in rch["added"] if r[0] == "company" and r[1] == u]
    dc = [r for r in dch["added"] if r[0] == "company" and r[1] == u]
    ro = [r for r in rch["added"] if r[0] == "org" and r[1] == name]
    do = [r for r in dch["added"] if r[0] == "org" and r[1] == name]
    ru = [r for r in rch["added"] if r[0] == "uol" and r[1] == u]
    du = [r for r in dch["added"] if r[0] == "uol" and r[1] == u]
    if not (len(rc) == len(dc) == len(ro) == len(do) == len(ru) == len(du) == 1):
        return None
    if parts(rc[0])[:-1] != parts(dc[0])[:-1] or parts(dc[0])[-1] != "-" or parts(rc[0])[-1] != name or \
            not HEX12.fullmatch(parts(ro[0])[0]) or not parts(ro[0])[1:] == parts(do[0])[1:] == ["Company"] or \
            not parts(ru[0])[1:] == parts(du[0])[1:] == ["1"] or parts(ru[0])[0] == parts(du[0])[0]:
        return None
    actor = req["meta"]["user"]
    notice = ["note", u, f'Company Verified|"{name}" has been verified.|{SYSTEM}']
    return [*rc, *ro, *ru, sal(actor, "COMPANY_VERIFY", u, "company"), notice], [*dc, *do, *du]


def r_grant(req, dj, rs, diffs, ctx, kinds: tuple) -> str | None:
    got = single(req, "POST")
    if got is None or not answered(dj, rs, diffs):
        return None
    _, u, title = got
    tier, delta, extra = req["body"].get("mentor_tier"), rows_delta(diffs), grant_rows(req, diffs, u, title)
    if extra is None:
        return None
    made = title == "Company" and any(r[0] == "company" for r in delta[1]["added"])  # a new company
    kind = ("intern" if title in MEMBER_TITLES else "campus" if title == "Mentor" and tier == "CAMPUS_MENTOR"
            else "company" if made else "plain")
    if kind not in kinds:
        return None
    rs_add, dj_add = extra
    if made:
        more = company_rows(req, delta, u)
        if more is None:
            return None
        rs_add, dj_add = rs_add + more[0], dj_add + more[1]
    if not plus(delta, rs_add, dj_add):
        return None
    heard = discord(diffs)
    if heard is not None:
        made = [t for _, t in links(delta[1], "added", u) if t in MEMBER_TITLES]
        want = sorted(heard[0] + [f"bulk-role{SEP}update{SEP}{t}{SEP}{u}" for t in made])
        if kind != "intern" or not made or heard[1] != want:
            return None
    return f"{title} grant: {len(rs_add)} row(s) Rust alone writes, {len(dj_add)} Django alone"


def r_grant_plain(req, dj, rs, diffs, ctx):
    return r_grant(req, dj, rs, diffs, ctx, ("plain",))


def r_grant_intern(req, dj, rs, diffs, ctx):
    return r_grant(req, dj, rs, diffs, ctx, ("intern",)) if discord(diffs) else None


def r_grant_campus(req, dj, rs, diffs, ctx):
    return r_grant(req, dj, rs, diffs, ctx, ("campus",))


def r_grant_company(req, dj, rs, diffs, ctx):
    return r_grant(req, dj, rs, diffs, ctx, ("company",))


def r_bulk(req, dj, rs, diffs, ctx):
    m = re.search(r"/roles/bulk-assign/([0-9a-f-]{36})/$", req["path"])
    got = rows_delta(diffs)
    if req["method"] != "POST" or not m or got is None or not answered(dj, rs, diffs) or discord(diffs):
        return None
    title, actor = title_of(req, m.group(1)), req["meta"]["user"]
    given = [u for u, t in links(got[1], "added") if t == (req["meta"]["fx"]["plain_title"] if title == "Plain"
                                                            else title)]
    if given and plus(got, [sal(actor, "ROLE_LINK_VERIFY", u, "user_role_link") for u in given]):
        return f"{len(given)} user(s) given {title}"
    return None


# ---------------------------------------------------------------------------------------------------- removals

def r_revoke(req, dj, rs, diffs, ctx, kinds: tuple) -> str | None:
    got, delta, heard = single(req, "DELETE"), rows_delta(diffs), discord(diffs)
    if got is None or delta is None or heard is None or not answered(dj, rs, diffs):
        return None
    actor, u, title = got
    kind = title if title in ("Mentor", "Company") else "plain"
    taken = links(delta[1], "removed", u)
    if kind not in kinds or not any(t == (req["meta"]["fx"]["plain_title"] if title == "Plain" else title)
                                    for _, t in taken):
        return None
    rs_add, dj_add = [sal(actor, "ROLE_LINK_DELETE", u, "user_role_link")], []
    if kind == "Mentor":
        rejected = [r for r in delta[0]["added"] if r[0] == "app" and r[1] == u and parts(r)[2] == "REJECTED"]
        revoked = [[r[0], r[1], r[2].replace("|REJECTED|", "|GRANT_REVOKED|", 1)] for r in rejected]
        dj_add += rejected
        rs_add += revoked + [sal(actor, "MENTOR_REVOKE", u, "mentor_application") for _ in revoked]
        if not rejected:
            return None
    if kind == "Company":
        names = [parts(r)[0] for r in delta[1]["removed"] if r[0] == "company" and r[1] == u]
        if len(names) != 1:
            return None
        rs_add += [sal(actor, "COMPANY_DEACTIVATED", u, "company"),
                   ["note", u, f'Company Deactivated|"{names[0]}" has been deactivated.|{SYSTEM}']]
    want = sorted([f"bulk-role{SEP}delete{SEP}{t}{SEP}{u}" for _, t in taken]
                  + ([f"user-role{SEP}update{SEP}{u}"] if kind == "Mentor" else []))
    if plus(delta, rs_add, dj_add) and heard[0] == [f"user-role{SEP}delete{SEP}None"] and heard[1] == want:
        return f"{title} removed from one user: {len(taken)} link(s), {len(rs_add)} row(s) Rust alone writes"
    return None


# ---------------------------------------------------------------------------------------------------- refusals

def exists(ctx, table: str, key: str) -> bool:
    return bool(sql(ctx["args"].rs_db, f"SELECT 1 FROM `{table}` WHERE id = %s", key))


def r_unknown(req, dj, rs, diffs, ctx):
    if any(d["path"].startswith("<") for d in diffs) or not envelope_only(diffs) or body(rs) != {}:
        return None
    b = jbody(req)
    m = re.search(r"/roles/bulk-assign/([0-9a-f-]{36})/$", req["path"])
    if req["method"] == "POST" and m and not exists(ctx, "role", m.group(1)) and says(rs, 400, "Role not found.") \
            and dj["status"] == 400 and general(dj) == [] and list(body(dj) or {}) == ["role"]:
        return "the bulk path's role is unknown"
    if req["method"] != "POST" or not req["path"].endswith("/roles/user-role/") or not django_failed(dj):
        return None
    if b.get("user_id") and not exists(ctx, "user", b["user_id"]) and says(rs, 400, "No user with this id."):
        return "the user is unknown"
    if b.get("role_id") and not exists(ctx, "role", b["role_id"]) and says(rs, 400, "Role not found."):
        return "the role is unknown"
    return None


def r_unknown_users(req, dj, rs, diffs, ctx):
    users = jbody(req).get("users")
    if req["method"] != "POST" or "/roles/bulk-assign/" not in req["path"] or not isinstance(users, list) or \
            [d["path"] for d in diffs] != [".response.non_field_errors[0]"]:
        return None
    gone = [u for u in users if not exists(ctx, "user", u)]
    text = "One or more user IDs are invalid."
    if gone and diffs[0]["dj"] == text and diffs[0]["rs"] == f"{text} Not found: {', '.join(gone)}." and \
            dj["status"] == rs["status"] == 400:
        return f"{len(gone)} unknown id(s) named"
    return None


# ---------------------------------------------------------------------------------------------------- the sheet

def r_sheet(req, dj, rs, diffs, ctx):
    d, r = ok(dj), ok(rs)
    if req["method"] != "POST" or not req["path"].endswith("/roles/bulk-assign-excel/") or not (d and r) or \
            set(r) - set(d) != {"success_count", "error_count", "errors"}:
        return None
    if not (same_multiset(d["Success"], r["Success"]) and same_multiset(d["Failed"], r["Failed"])
            and r["success_count"] == len(r["Success"])
            and r["error_count"] == len(r["Failed"])
            and r["errors"] == [{k: f.get(k) for k in ("muid", "role", "error")} for f in r["Failed"]]):
        return None
    if not all(x["path"].startswith((".response.Success", ".response.Failed", ".response.success_count",
                                     ".response.error_count", ".response.errors", "<")) for x in diffs):
        return None
    got, actor = rows_delta(diffs), req["meta"]["user"]
    if got is None:
        return None
    given = links(got[1], "added")
    mentors = sorted({u for u, t in given if t == "Mentor"})
    rs_add = [sal(actor, "ROLE_LINK_VERIFY", u, "user_role_link") for u, _ in given]
    rs_add += [sal(actor, "MENTOR_VERIFY", u, "mentor_application") for u in mentors]
    rs_add += [x for x in got[1]["added"] if x[0] in MENTOR_ROWS and x[1] in mentors]
    if len(given) != len(r["Success"]) or not plus(got, rs_add):
        return None
    heard = discord(diffs)
    if heard is not None:
        bulk = [m for m in heard[0] if m.startswith(f"bulk-role{SEP}update{SEP}Mentor{SEP}")]
        ids = sorted(i for m in bulk for i in m.split(SEP)[3].split(","))
        want = sorted([m for m in heard[0] if m not in bulk] + [f"user-role{SEP}update{SEP}{u}" for u in mentors])
        if ids != mentors or heard[1] != want:
            return None
    return f"{len(given)} granted, {len(r['Failed'])} refused; the counts and errors added"


RULES = (("W3-ROL-23", r_grant_plain), ("W3-ROL-23", r_bulk), ("W3-ROL-23-W4-INT-10", r_grant_intern),
         ("W3-ROL-23-W4-MEN-8", r_grant_campus), ("W3-ROL-23-W4-COM-3-W4-COM-10", r_grant_company),
         ("W3-ROL-23-W3-ROL-12", lambda *a: r_revoke(*a, ("plain",))),
         ("W3-ROL-23-W3-ROL-25-W3-ROL-12-D-Q2", lambda *a: r_revoke(*a, ("Mentor",))),
         ("W3-ROL-23-W4-COM-10-W3-ROL-12", lambda *a: r_revoke(*a, ("Company",))),
         ("W3-ROL-2", r_unknown), ("W3-ROL-8", r_unknown_users), ("W3-ROL-10-W3-ROL-11", r_sheet))
