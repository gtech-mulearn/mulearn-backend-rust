"""Wave 2 achievement cases (`crates/achievements`): the catalog and its writes, rules, claiming, the admin
tools around issuing, the logs, the public list and credential links.

Each seed starts again from the copy's own achievements: setup deletes every `PW2A` achievement in both
copies (its rules, holdings, grants and audit rows go with it, by their keys) and inserts the seed's, with
fixed ids: `PW2A{seed} plain` (a met rule, v2, over an inactive v1), `far` (a rule no one meets), `vc`
(has_vc, no rule), `held` (a stored icon, held by the three users) and `spare` (held by no one). Three
roleless users of the seed act with the Admin: `holder` and `other` show their profile, `private` does
not. Reads run first, then the writes both servers make alike; the writes that leave an intended
difference run last, each on a user and achievement of its own, so no later answer of the seed sees it.
"""

from __future__ import annotations

import io
import struct
import urllib.parse
import uuid
import zipfile
import zlib

from ..core import mint, sql
from .tasks import ADMIN, ROLELESS

A = "/api/v1/dashboard/achievement"
ISSUER = "https://vc.parity.example"
NOBODY = "parity-nobody@mulearn"
ICON = "achievements/icons/parity-held.png"
LINK = "https://img.example/vc.png"
TIES = '{"milestone_type": "total_karma", "required_value": 0}'
# name -> (has_vc, icon)
CATALOG = {"plain": (0, ""), "far": (0, ""), "vc": (1, LINK), "held": (0, ICON), "spare": (0, "")}
# rule -> (achievement, version, conditions, is_active, seconds after WHEN)
SEED_RULES = {"plain_v1": ("plain", 1, TIES, 0, 1), "plain_v2": ("plain", 2, TIES, 1, 2),
         "far_v1": ("far", 1, '{"milestone_type": "total_karma", "required_value": 1000000000000}', 1, 3)}
# holding -> (user, achievement, vc_url, seconds after WHEN)
HOLDINGS = {"holder_held": ("holder", "held", "", 4), "private_held": ("private", "held", "https://elsewhere.example/p", 5),
            "other_held": ("other", "held", "", 6)}
# audit row -> (achievement, action, seconds after WHEN), all the holder's
AUDITS = {"audit_issued": ("held", "issued", 4), "audit_revoked": ("plain", "revoked", 7)}
MADE_RULE = (r"\.response\.rule_id",)


def aid(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w2a/{seed}/{name}"))


def aname(seed: int, name: str) -> str:
    return f"PW2A{seed} {name}"


def at(secs: int) -> str:
    return f"2026-12-01 00:00:{secs:02d}"


def achievement_fixtures(db: str, seed: int) -> dict:
    """Three roleless users with a wallet and settings, from the far end of the list (other cases take the
    first ones), and the Admin."""
    users = sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ROLELESS}
                          AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)
                          AND EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id)
                        ORDER BY u.id DESC LIMIT 3 OFFSET {3 * seed}""")
    return {"holder": users[0], "private": users[1], "other": users[2], "admin": sql(db, ADMIN)[0]}


def setup_achievements(args, fx: dict, seed: int) -> None:
    admin = fx["admin"][0]
    for db in (args.dj_db, args.rs_db):
        sql(db, "DELETE FROM achievement WHERE name LIKE 'PW2A%'")
        for who, public in (("holder", "1"), ("private", "0"), ("other", "1")):
            sql(db, "UPDATE user_settings SET is_public = %s WHERE user_id = %s", public, fx[who][0])
        for i, (name, (has_vc, icon)) in enumerate(CATALOG.items()):
            sql(db, """INSERT INTO achievement (id, name, level_id, description, icon, has_vc, tags, type, updated_by,
                         updated_at, created_by, created_at, template_id)
                       VALUES (%s, %s, NULL, 'parity achievement', %s, %s, '["parity"]', 'Badge', %s, %s, %s, %s, NULL)""",
                aid(seed, name), aname(seed, name), icon, str(has_vc), admin, at(i), admin, at(i))
        for key, (name, version, conditions, active, secs) in SEED_RULES.items():
            sql(db, """INSERT INTO achievement_rule (id, achievement_id, version, rule_type, conditions, is_active,
                         created_by, created_at, updated_at) VALUES (%s, %s, %s, 'milestone', %s, %s, %s, %s, %s)""",
                aid(seed, key), aid(seed, name), str(version), conditions, str(active), admin, at(secs), at(secs))
        for key, (who, name, vc_url, secs) in HOLDINGS.items():
            sql(db, """INSERT INTO user_achievements_log (id, user_id, achievement_id, is_issued, vc_url, updated_by,
                         updated_at, created_by, created_at, rule_version)
                       VALUES (%s, %s, %s, 0, NULLIF(%s, ''), %s, %s, %s, %s, 1)""",
                aid(seed, key), fx[who][0], aid(seed, name), vc_url, admin, at(secs), admin, at(secs))
        for key, (name, action, secs) in AUDITS.items():
            sql(db, """INSERT INTO achievement_audit_log (id, user_id, achievement_id, action, rule_version, metadata,
                         performed_by, created_at) VALUES (%s, %s, %s, %s, 1, '{"source": "parity"}', %s, %s)""",
                aid(seed, key), fx["holder"][0], aid(seed, name), action, admin, at(secs))


def png() -> bytes:
    """A 1x1 PNG."""
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"\x00\xff\x00\x00")) + chunk(b"IEND", b""))


def workbook(rows: list[list[str]]) -> bytes:
    """A one-sheet .xlsx of inline-string cells, as openpyxl and calamine both read."""
    ns = "http://schemas.openxmlformats.org"
    cells = lambda r, row: "".join(  # noqa: E731
        f'<c r="{chr(65 + c)}{r}" t="inlineStr"><is><t>{v}</t></is></c>' for c, v in enumerate(row) if v)
    data = "".join(f'<row r="{i}">{cells(i, row)}</row>' for i, row in enumerate(rows, start=1))
    parts = {
        "[Content_Types].xml": f'<Types xmlns="{ns}/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" '
        'ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/'
        'vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/'
        'sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        '</Types>',
        "_rels/.rels": f'<Relationships xmlns="{ns}/package/2006/relationships"><Relationship Id="rId1" '
        f'Type="{ns}/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>',
        "xl/workbook.xml": f'<workbook xmlns="{ns}/spreadsheetml/2006/main" xmlns:r="{ns}/officeDocument/2006/'
        'relationships"><sheets><sheet name="Sheet" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": f'<Relationships xmlns="{ns}/package/2006/relationships"><Relationship '
        f'Id="rId1" Type="{ns}/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>'
        '</Relationships>',
        "xl/worksheets/sheet1.xml": f'<worksheet xmlns="{ns}/spreadsheetml/2006/main"><sheetData>{data}'
        '</sheetData></worksheet>',
    }
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        for name, text in parts.items():
            z.writestr(name, text)
    return out.getvalue()


def multipart(fields: dict, files: dict) -> dict:
    """A request's `body` and `ctype` for a multipart form; `files` maps a field to (filename, type, bytes)."""
    b = "parity-boundary-7d3f"
    parts = [f'--{b}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode() for k, v in fields.items()]
    for k, (name, ctype, data) in files.items():
        head = f'--{b}\r\nContent-Disposition: form-data; name="{k}"; filename="{name}"\r\nContent-Type: {ctype}\r\n\r\n'
        parts.append(head.encode() + data + b"\r\n")
    return {"body": b"".join(parts) + f"--{b}--\r\n".encode(), "ctype": f"multipart/form-data; boundary={b}"}


def achievement_requests(fx: dict, seed: int) -> list[dict]:
    s = seed
    tok = {k: mint(*fx[k][:2]) for k in ("admin", "holder", "private", "other")}
    reqs: list[dict] = []
    ids = lambda name: aid(s, name)  # noqa: E731
    holder, other, admin = fx["holder"][1], fx["other"][1], fx["admin"][1]
    # μIDs can hold letters such as ë: a path carries them percent-encoded, as a browser sends them.
    at = lambda muid: urllib.parse.quote(muid, safe="")  # noqa: E731

    def add(name, method, path, who="admin", body=None, write=True, **kw):
        sent = {} if body is None else {"body": body}
        reqs.append({"name": f"a:{name}", "method": method, "path": A + path, "token": tok.get(who),
                     "meta": {"seed": s, "fx": fx}, "check": tuple(ACH_CHECKS) if write else (), **sent, **kw})

    def read(name, path, who="admin", **kw):
        add(name, "GET", path, who=who, write=False, **kw)

    # Reads.
    read("list", "/list/", who="holder")
    read("list-marked", f"/list/?user_id={fx['holder'][0]}")
    read("list-marked-own", f"/list/?user_id={fx['private'][0]}", who="private")
    read("list-marked-private", f"/list/?user_id={fx['private'][0]}", who="other")
    read("list-anonymous", "/list/", who=None)
    read("eligible", "/eligible/", who="holder")
    read("progress", "/progress/", who="holder")
    read("simulate", f"/simulate/{at(holder)}/")
    read("simulate-missing", f"/simulate/{NOBODY}/")
    read("simulate-learner", f"/simulate/{at(holder)}/", who="holder")
    read("debug", f"/debug/{at(holder)}/{ids('plain')}/")
    read("debug-no-rule", f"/debug/{at(holder)}/{ids('vc')}/")
    read("rules", "/rules/")
    read("rule", f"/rules/{ids('plain_v2')}/")
    read("rule-missing", f"/rules/{ids('nothing')}/")
    read("public", f"/list/user/{at(holder)}/", who=None)
    read("public-private", f"/list/user/{at(fx['private'][1])}/", who=None)
    read("public-missing", f"/list/user/{NOBODY}/", who=None)
    read("audit", f"/audit/{at(holder)}/")
    read("audit-missing", f"/audit/{NOBODY}/")
    read("issued-log", "/issued-log/?perPage=5")
    read("issued-search", f"/issued-log/?search=PW2A{s}")
    # Claiming and credential links.
    add("claim-far", "POST", f"/claim/{ids('far')}/", who="holder")
    add("claim", "POST", f"/claim/{ids('plain')}/", who="holder")
    add("claim-again", "POST", f"/claim/{ids('plain')}/", who="holder")
    add("claim-unruled", "POST", f"/claim/{ids('vc')}/", who="holder")
    add("vc-empty", "POST", "/issue-vc/", who="holder", body={})
    add("vc-not-held", "POST", "/issue-vc/", who="holder", body={"achievement_id": ids("spare"), "vc_url": f"{ISSUER}/c/0"})
    add("vc", "POST", "/issue-vc/", who="holder", body={"achievement_id": ids("held"), "vc_url": f"{ISSUER}/c/{s}"})
    add("vc-again", "POST", "/issue-vc/", who="holder", body={"achievement_id": ids("held"), "vc_url": f"{ISSUER}/c/9"})
    # Issuing by hand.
    add("manual-empty", "POST", "/manual-issue/", body={})
    add("manual-no-user", "POST", "/manual-issue/", body={"muid": NOBODY, "achievement_id": ids("far")})
    add("manual", "POST", "/manual-issue/", body={"muid": other, "achievement_id": ids("far")})
    add("manual-again", "POST", "/manual-issue/", body={"muid": other, "achievement_id": ids("far")})
    add("revoke", "POST", "/revoke/", body={"muid": other, "achievement_id": ids("far"), "reason": "parity"})
    add("revoke-again", "POST", "/revoke/", body={"muid": other, "achievement_id": ids("far")})
    # Rules.
    far = {"milestone_type": "total_karma", "required_value": 5}
    add("rule-empty", "POST", "/rules/create/", body={})
    add("rule-create", "POST", "/rules/create/", body={"achievement_id": ids("far"), "rule_type": "milestone",
                                                        "conditions": far}, mask=MADE_RULE)
    add("rule-patch", "PATCH", f"/rules/{ids('plain_v1')}/",
        body={"conditions": {"milestone_type": "total_tasks", "required_value": 3}})
    add("rule-patch-unknown", "PATCH", f"/rules/{ids('plain_v1')}/", body={"version": 9})
    add("rule-patch-empty", "PATCH", f"/rules/{ids('plain_v1')}/", body={})
    add("rule-patch-missing", "PATCH", f"/rules/{ids('nothing')}/", body={"conditions": {}})
    add("rule-deactivate", "POST", f"/rules/{ids('plain_v2')}/deactivate/")
    add("rule-activate", "POST", f"/rules/{ids('plain_v2')}/activate/")
    add("rule-activate-again", "POST", f"/rules/{ids('plain_v2')}/activate/")
    add("rule-deactivate-missing", "POST", f"/rules/{ids('nothing')}/deactivate/")
    # The catalog.
    add("update", "PUT", f"/update/{ids('spare')}/", body={"name": aname(s, "spare 2"), "description": "edited",
                                                         "tags": ["a"], "has_vc": "true", "type": "Badge"})
    add("update-missing", "PUT", f"/update/{ids('nothing')}/", body={"name": "x"})
    add("update-level", "PUT", f"/update/{ids('spare')}/", body={"level_id": "no-such-level"})
    add("create-missing", "POST", "/create/", body={"name": aname(s, "x")})
    made = {"name": aname(s, "made"), "description": "made by parity", "tags": ["p"], "type": "Badge",
            "has_vc": False, "icon": "https://img.example/m.png"}
    add("create", "POST", "/create/", body=made)
    add("create-taken", "POST", "/create/", body=made)
    add("create-form", "POST", "/create/", form=True, body={"name": aname(s, "form"), "description": "a form",
                                                           "tags": '["f"]', "type": "Badge", "has_vc": "yes"})
    add("create-icon", "POST", "/create/", **multipart(
        {"name": aname(s, "icon"), "description": "an icon", "tags": '["i"]', "type": "Badge", "has_vc": "false"},
        {"icon": ("icon.png", "image/png", png())}))
    add("delete", "DELETE", f"/delete/{ids('spare')}/")
    add("delete-missing", "DELETE", f"/delete/{ids('nothing')}/")
    # Bulk issue.
    add("bulk-no-file", "POST", "/bulk-issue/", **multipart({"note": "none"}, {}))
    add("bulk-bad-file", "POST", "/bulk-issue/", **multipart({}, {"excel_file": ("a.xlsx", "application/octet-stream",
                                                                                b"not a workbook")}))
    add("bulk", "POST", "/bulk-issue/", **multipart({}, {"excel_file": ("b.xlsx", "application/octet-stream", workbook([
        ["muid", "achievement_id"], [holder, ids("far")], [NOBODY, ids("far")], [holder, ids("nothing")],
        [other, ids("vc")], ["", ""], [other, ids("vc")]]))}))
    # Last: writes that leave an intended difference, each on a user and achievement of its own.
    add("update-unknown", "PUT", f"/update/{ids('far')}/", body={"created_by": fx["other"][0]})
    add("update-is-active", "PUT", f"/update/{ids('far')}/", body={"is_active": False, "description": "still on"})
    add("update-form-tags", "PUT", f"/update/{ids('far')}/", form=True, body={"tags": '["b"]'})
    add("vc-foreign", "POST", "/issue-vc/", who="other", body={"achievement_id": ids("held"),
                                                              "vc_url": "https://elsewhere.example/o"})
    add("manual-vc", "POST", "/manual-issue/", body={"muid": holder, "achievement_id": ids("vc")})
    add("manual-self", "POST", "/manual-issue/", body={"muid": admin, "achievement_id": ids("far")})
    add("bulk-self", "POST", "/bulk-issue/", **multipart({}, {"excel_file": ("c.xlsx", "application/octet-stream",
                                                                             workbook([["muid", "achievement_id"],
                                                                                       [admin, ids("plain")]]))}))
    add("rule-streak", "POST", "/rules/create/", body={"achievement_id": ids("plain"), "rule_type": "streak",
                                                       "conditions": {"streak_type": "daily", "required_streak": 3}})
    add("rule-not-object", "POST", "/rules/create/", body={"achievement_id": ids("plain"), "rule_type": "milestone",
                                                           "conditions": "x"})
    add("rule-no-achievement", "POST", "/rules/create/", body={"achievement_id": ids("nothing"),
                                                               "rule_type": "milestone", "conditions": far})
    add("rule-activate-second", "POST", f"/rules/{ids('far_v1')}/activate/")
    add("create-svg", "POST", "/create/", **multipart(
        {"name": aname(s, "svg"), "description": "an svg", "tags": "[]", "type": "Badge", "has_vc": "false"},
        {"icon": ("icon.svg", "image/svg+xml", b'<svg xmlns="http://www.w3.org/2000/svg"/>')}))
    add("create-long", "POST", "/create/", body={**made, "name": aname(s, "x" * 80)})
    add("delete-held", "DELETE", f"/delete/{ids('held')}/")
    return reqs


ACH_CHECKS = {
    "ach_catalog": """SELECT name, description, IF(icon LIKE 'achievements/icons/%', 'file', IFNULL(icon, '-')), has_vc,
                             CAST(tags AS CHAR), type, IFNULL(level_id, '-'), IFNULL(template_id, '-'), created_by,
                             updated_by
                      FROM achievement WHERE name LIKE %s ORDER BY name""",
    "ach_rules": """SELECT a.name, r.version, r.rule_type, CAST(r.conditions AS CHAR), IFNULL(r.is_active, '-'), r.created_by
                    FROM achievement_rule r JOIN achievement a ON a.id = r.achievement_id
                    WHERE a.name LIKE %s ORDER BY 1, 2""",
    "ach_holdings": """SELECT a.name, l.user_id, l.is_issued, IFNULL(l.vc_url, '-'), IFNULL(l.rule_version, '-'),
                              l.created_by, l.updated_by
                       FROM user_achievements_log l JOIN achievement a ON a.id = l.achievement_id
                       WHERE a.name LIKE %s ORDER BY 1, 2, 3""",
    "ach_grants": """SELECT a.name, g.user_id, g.status, g.granted_by, g.source
                     FROM achievement_eligibility_grant g JOIN achievement a ON a.id = g.achievement_id
                     WHERE a.name LIKE %s ORDER BY 1, 2""",
    "ach_audits": """SELECT a.name, g.user_id, g.action, IFNULL(g.rule_version, '-'), IFNULL(CAST(g.metadata AS CHAR), '-'),
                            IFNULL(g.performed_by, '-')
                     FROM achievement_audit_log g JOIN achievement a ON a.id = g.achievement_id
                     WHERE a.name LIKE %s ORDER BY 1, 2, 3, 4, 5""",
}


def ach_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return sql(db, ACH_CHECKS[check], f"PW2A{meta['seed']} %")
