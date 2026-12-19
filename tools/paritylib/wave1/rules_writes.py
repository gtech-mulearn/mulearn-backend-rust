"""Wave 1 write rules (W1-B3 to B6, B23, B28 to B30, B47). Each checks the answer and what the write
changed in each copy (`<rows:...>` holds `{added, removed}` per server)."""

from __future__ import annotations

from ..core import general, only_paths
from .oracle import column, is_error, ok

NONE = {"added": [], "removed": []}
OUTSIDE = "You can change only partners linked to interest groups you lead. Ask an Admin to make this change."
DENIED = "You do not have the required role to access this page."
UNLINKED = "Community partner removed from your interest groups."


def rows(diffs: list[dict], check: str) -> tuple[dict, dict]:
    """Each server's change to `check`; equal changes are not in `diffs`."""
    for d in diffs:
        if d["path"] == f"<rows:{check}>":
            return d["dj"], d["rs"]
    return {}, {}


def no_row_diffs(diffs: list[dict]) -> bool:
    return not any(d["path"].startswith("<rows:") for d in diffs)


def server_error(res: dict) -> bool:
    return res["status"] == 500 and general(res) == ["Something went wrong. Please try again."]


def fields(res: dict, errors: dict, general_text: str | None = None) -> bool:
    """DRF field errors: `general: [{field: [..]}]` (locations) or beside `general: ["Invalid data."]`."""
    j = res["json"]
    if res["status"] != 400 or not isinstance(j, dict):
        return False
    m = j.get("message") or {}
    if general_text is None:
        return m.get("general") == [errors]
    return m.get("general") == [general_text] and all(m.get(k) == v for k, v in errors.items())


def r_b3_unknown(req, dj, rs, diffs, ctx):
    if req["name"] not in ("loc:rename-unknown", "loc:delete-unknown") or not server_error(dj):
        return None
    level = "State" if "/states/" in req["path"] else "District"
    if is_error(rs, 400, f"{level} not found") and no_row_diffs(diffs):
        return f"unknown id: Django 500, Rust 400 {level} not found"
    return None


def r_b4_bodies(req, dj, rs, diffs, ctx):
    if req["name"] == "loc:not-object" and server_error(dj) and no_row_diffs(diffs) and \
            fields(rs, {"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}):
        return "a JSON list: Django 500, Rust DRF's 400"
    if req["name"] == "loc:form" and server_error(dj) and rs["status"] == 200:
        a, b = rows(diffs, "locations")
        admin = ctx["fx"]["admin"][0]
        if a == NONE and b == {"added": [["country", req["body"]["label"], "", admin, admin]], "removed": []}:
            return "a form body: Django 500, Rust creates the country"
    return None


def r_b47_names(req, dj, rs, diffs, ctx):
    if req["name"] == "loc:long-name" and server_error(dj) and no_row_diffs(diffs) and \
            fields(rs, {"label": ["Ensure this field has no more than 75 characters."]}):
        return "a name over 75 characters: Django 500, Rust the field error"
    if req["name"] == "loc:same-name" and dj["status"] == 200 and rs["status"] == 400:
        a, b = rows(diffs, "locations")
        label = req["body"]["label"]
        taken = column("SELECT COUNT(*) FROM country WHERE name = %s", ctx, label)  # the collation folds case
        if b == NONE and [r[1] for r in a.get("added", [])] == [label] and not a["removed"] and int(taken[0]) >= 1:
            return "a country name already used (other case): Django saved a second, Rust refuses"
    return None


def r_b5_created_by(req, dj, rs, diffs, ctx):
    if req["name"] != "loc:created-by" or not only_paths(diffs, ".response.created_by", "<rows:locations>"):
        return None
    admin, sent = ctx["fx"]["admin"][0], req["body"]["created_by"]
    a, b = rows(diffs, "locations")
    if dj["json"]["response"]["created_by"] != sent or rs["json"]["response"]["created_by"] != admin:
        return None
    if [r[:3] + [r[4]] for r in a["added"]] == [r[:3] + [r[4]] for r in b["added"]] and a["removed"] == b["removed"] \
            and [r[3] for r in a["added"]] == [sent] and [r[3] for r in b["added"]] == [admin]:
        return "created_by in the body: Django stored it, Rust keeps the creator"
    return None


def r_b6_in_use(req, dj, rs, diffs, ctx):
    if req["name"] != "loc:delete-used" or dj["status"] != 200 or rs["status"] != 400:
        return None
    if general(rs) != ["This district is in use (organizations: 1) and cannot be deleted."]:
        return None
    (la, lb), (oa, ob) = rows(diffs, "locations"), rows(diffs, "orgs")
    if lb in ({}, NONE) and ob in ({}, NONE) and len(la.get("removed", [])) == 1 and len(oa.get("removed", [])) == 1:
        return "a district in use: Django deleted it and its organisation, Rust refuses"
    return None


def partner_row(req: dict, links: str, website: str = "<null>") -> list:
    return [req["body"]["name"], website, "<null>", links]


def r_b23_repeats(req, dj, rs, diffs, ctx):
    if not req["name"].endswith("-repeat") or not server_error(dj) or rs["status"] != 200:
        return None
    _, b = rows(diffs, "partners")
    if req["name"] == "cp:create-repeat" and b == {"added": [partner_row(req, "AI")], "removed": []}:
        return "a repeated group id: Django 500, Rust links it once"
    name = column("SELECT name FROM community_partner WHERE id = %s", ctx, req["path"].rstrip("/").rsplit("/", 1)[1])
    old = [name[0], "ftp://legacy.example.test", "<null>", "CLOUD"] if name else None
    if req["name"] == "cp:edit-repeat" and b == {"added": [old[:3] + ["WEB"]], "removed": [old]}:
        return "a repeated group id: Django 500 after dropping the links, Rust links it once"
    return None


def r_b30_links(req, dj, rs, diffs, ctx):
    if req["name"] != "cp:create-ftp" or dj["status"] != 200:
        return None
    a, b = rows(diffs, "partners")
    if fields(rs, {"website": ["Enter a valid URL."]}, "Invalid data.") and b == NONE \
            and a == {"added": [partner_row(req, "", req["body"]["website"])], "removed": []}:
        return "a non-http link: Django saved it, Rust refuses"
    return None


def r_b29_leads(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("cp:lead-") or dj["status"] != 403 or general(dj) != [DENIED]:
        return None
    pid = req["path"].rstrip("/").rsplit("/", 1)[1]
    links = set(column("""SELECT ig.code FROM ig_community_partner_link l JOIN interest_group ig ON ig.id = l.ig_id
                          WHERE l.community_partner_id = %s""", ctx, pid))
    if req["name"] == "cp:lead-other" and is_error(rs, 400, OUTSIDE) and no_row_diffs(diffs) and links - {"WEB"}:
        return "a per-IG lead on another group's partner: Django 403 (no role), Rust 400"
    a, b = rows(diffs, "partners")
    if req["name"] == "cp:lead-own" and rs["status"] == 200 and links == {"WEB"} and a in ({}, NONE) \
            and len(b.get("added", [])) == 1 and b["added"][0][2] == req["body"]["description"]:
        return "a per-IG lead on their own group's partner: Django 403 (no role), Rust saves it (ADR 0032)"
    if req["name"] == "cp:lead-unlink" and rs["status"] == 200 and general(rs) == [UNLINKED] \
            and a in ({}, NONE) and links == {"AI", "WEB"} and len(b.get("removed", [])) == 1 \
            and len(b.get("added", [])) == 1 and b["removed"][0][:3] == b["added"][0][:3] \
            and (b["removed"][0][3], b["added"][0][3]) == ("AI,WEB", "AI"):
        return "a per-IG lead deleting a shared partner: Django 403 (no role), Rust takes it off WEB only (ADR 0032)"
    return None


def r_b28_college(req, dj, rs, diffs, ctx):
    if req["name"] != "college:move" or not ok(dj, rs):
        return None
    a, b = rows(diffs, "college")
    note = " It waits for the campus to approve it."
    msg_ok = general(rs) == [general(dj)[0] + "." + note] if general(dj) else False
    if not only_paths(diffs, ".message.general", ".response.verified", "<rows:college>") or not msg_ok:
        return None
    if rs["json"]["response"].get("verified") is not False or "verified" in dj["json"]["response"]:
        return None
    flip = lambda d: [[r[0], "x", r[2]] for r in d.get("added", [])]  # noqa: E731
    if a and b and a["removed"] == b["removed"] and flip(a) == flip(b) \
            and [r[1] for r in a["added"]] == ["1"] and [r[1] for r in b["added"]] == ["0"]:
        return "a moved membership waits for the campus to approve it (ADR 0028)"
    return None


RULES = [("W1-B3", r_b3_unknown), ("W1-B4", r_b4_bodies), ("W1-B47", r_b47_names), ("W1-B5", r_b5_created_by),
         ("W1-B6", r_b6_in_use), ("W1-B23", r_b23_repeats), ("W1-B30", r_b30_links), ("W1-B29", r_b29_leads),
         ("W1-B28", r_b28_college)]
