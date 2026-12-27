"""Wave 0 rules: each explains one intended difference (B1-B25, D1, D2) after checking the data behind it.
PR-3494 (rules_year.py) sets aside the profile form's graduation year and judges the rest with these.
"""

from __future__ import annotations

import collections

from ..core import call, canon, diff, general, norm, only_paths, placeholders, rows_of, rust_fold, sql
from .requests import rows_for
from .rules_year import with_year


MONTH = ("k.created_at >= DATE_FORMAT(UTC_TIMESTAMP(), '%Y-%m-01') "
         "AND k.created_at < DATE_FORMAT(UTC_TIMESTAMP(), '%Y-%m-01') + INTERVAL 1 MONTH")


def user_has(db: str, uid: str, table: str) -> bool:
    return bool(sql(db, f"SELECT 1 FROM {table} WHERE user_id = %s LIMIT 1", uid))


def r_b1(req, dj, rs, diffs, ctx):
    m = req["meta"]
    if m.get("kind") != "no_wallet" or dj["status"] != 500 or rs["status"] != 200:
        return None
    if user_has(ctx["args"].dj_db, m["user"], "wallet"):
        return None
    karma = (rs["json"].get("response") or {}).get("karma", 0) if isinstance(rs["json"].get("response"), dict) else 0
    return "no wallet row: Django 500, Rust karma 0" if karma in (0, None) else None


def r_b2(req, dj, rs, diffs, ctx):
    m = req["meta"]
    if m.get("kind") != "no_settings" or dj["status"] != 500 or user_has(ctx["args"].dj_db, m["user"], "user_settings"):
        return None
    if rs["status"] == 400 and general(rs) == ["Private Profile"]:
        return "no user_settings row: Django 500, Rust treats it as private"
    return None


def r_b3(req, dj, rs, diffs, ctx):
    m = req["meta"]
    if m.get("kind") not in ("unknown", "suspended") or dj["status"] != 500:
        return None
    active = sql(ctx["args"].dj_db, "SELECT 1 FROM user WHERE muid = %s AND suspended_at IS NULL "
                                    "AND suspended_by IS NULL", m["muid"])
    if not active and rs["status"] == 400 and general(rs) == ["Invalid muid"]:
        return f"{m['kind']} muid: Django 500, Rust 400 Invalid muid"
    return None


def r_b4(req, dj, rs, diffs, ctx):
    if req["name"] != "own:karma-feed/" or not only_paths(diffs, ".response.top_college"):
        return None
    # Suspended users still count for their college (docs/modules/profile/feed.md), as in Django.
    oracle = sql(ctx["args"].dj_db, """
        SELECT o.title, SUM(m.k) FROM
          (SELECT k.user_id, SUM(k.karma) k FROM karma_activity_log k
           WHERE k.appraiser_approved = 1
             AND k.created_at >= DATE_FORMAT(UTC_TIMESTAMP() - INTERVAL 1 MONTH, '%Y-%m-01')
             AND k.created_at < DATE_FORMAT(UTC_TIMESTAMP(), '%Y-%m-01') GROUP BY k.user_id) m
        JOIN (SELECT DISTINCT l.user_id, l.org_id FROM user_organization_link l
              JOIN organization o ON o.id = l.org_id AND o.org_type = 'College') c ON c.user_id = m.user_id
        JOIN organization o ON o.id = c.org_id
        GROUP BY o.id, o.title ORDER BY 2 DESC""")
    top = rs["json"]["response"]["top_college"]
    best = int(oracle[0][1]) if oracle else 0
    winners = {t for t, k in oracle if int(k) == best}
    if top["karma"] == best and (top["name"] in winners or (not oracle and top["name"] is None)):
        return f"top college recomputed (College orgs, distinct links, approved, UTC last month) = {best}"
    return None


def month_sums(db: str, muids: list[str]) -> dict[str, tuple[int, int]]:
    if not muids:
        return {}
    rows = sql(db, f"""SELECT u.muid, CAST(SUM(CASE WHEN k.appraiser_approved = 1 THEN k.karma ELSE 0 END) AS SIGNED),
                              CAST(SUM(k.karma) AS SIGNED)
                       FROM karma_activity_log k JOIN user u ON u.id = k.user_id
                       WHERE u.muid IN ({placeholders(len(muids))}) AND {MONTH} GROUP BY u.muid""", *muids)
    return {r[0]: (int(r[1]), int(r[2])) for r in rows}


def r_b5(req, dj, rs, diffs, ctx):
    if req["meta"].get("board") != "students-monthly" or dj["status"] != 200 or rs["status"] != 200:
        return None
    if not only_paths(diffs, ".response"):
        return None
    a, b = rows_of(dj), rows_of(rs)
    sums = month_sums(ctx["args"].rs_db, sorted({r["muid"] for r in a + b}))
    if any(sums.get(r["muid"], (0, 0))[1] != r["total_karma"] for r in a):
        return None
    if any(sums.get(r["muid"], (0, 0))[0] != r["total_karma"] for r in b):
        return None
    if any(x["total_karma"] < y["total_karma"] for x, y in zip(b, b[1:])):
        return None
    term = req["meta"].get("search")
    if term and term.strip():
        if any(term.casefold() not in (r["full_name"].casefold() + "\n" + r["muid"].casefold()) for r in a):
            return None
        if any(rust_fold(term) not in (rust_fold(r["full_name"]) + "\n" + rust_fold(r["muid"])) for r in b):
            return None
    return "monthly karma recomputed per row: Django counts every log, Rust approved logs only"


def r_b6(req, dj, rs, diffs, ctx):
    if not req["name"].endswith("-mentor") or dj["status"] != 200 or rs["status"] != 200:
        return None
    a, b = rows_of(dj), rows_of(rs)
    ids = [r["mentor_id"] for r in a]
    if not ids:
        return None
    suspended = {r[0] for r in sql(ctx["args"].dj_db, f"""SELECT id FROM user WHERE id IN ({placeholders(len(ids))})
                 AND (suspended_at IS NOT NULL OR suspended_by IS NOT NULL)""", *ids)}
    kept = [dict(r) for r in a if r["mentor_id"] not in suspended]
    for i, r in enumerate(kept, start=1):
        r["rank"] = i
    if suspended and not diff(norm(kept), norm(b)):
        return f"{len(suspended)} suspended mentor(s) listed by Django; the rest identical"
    return None


def full_board(base: str, path: str) -> list[dict]:
    rows, page = [], 1
    while True:
        res = call(base, {"method": "GET", "path": f"{path}?perPage=1000&pageIndex={page}"})
        rows += res["json"]["response"]["data"]
        if not res["json"]["response"]["pagination"]["isNext"]:
            return rows
        page += 1


def r_b7(req, dj, rs, diffs, ctx):
    """College boards: Django searched its cached list with str.casefold (accent-sensitive);
    Rust folds accents everywhere. Both search results are rebuilt from each side's full board."""
    term, board = req["meta"].get("search"), req["meta"].get("board")
    if not term or board not in ("college", "college-monthly") or dj["status"] != 200 or rs["status"] != 200:
        return None
    path = req["path"].split("?")[0]
    full_dj, full_rs = full_board(ctx["args"].django, path), full_board(ctx["args"].rust, path)
    if diff(norm(full_dj), norm(full_rs)):
        return None
    hit_dj = [r for r in full_dj if any(term.casefold() in str(r[f]).casefold() for f in ("title", "code"))]
    hit_rs = [r for r in full_rs if any(rust_fold(term) in rust_fold(str(r[f])) for f in ("title", "code"))]
    if diff(norm(hit_dj[:50]), norm(rows_of(dj))) or diff(norm(hit_rs[:50]), norm(rows_of(rs))):
        return None
    if dj["json"]["response"]["pagination"]["count"] != len(hit_dj) or \
            rs["json"]["response"]["pagination"]["count"] != len(hit_rs):
        return None
    return f"search {term!r}: Django {len(hit_dj)} hits (casefold only), Rust {len(hit_rs)} (accents folded)"


def r_b20(req, dj, rs, diffs, ctx):
    edge = req["meta"].get("edge", "")
    if edge not in ("pageIndex=0", "pageIndex=-3"):
        return None
    page1 = {**req, "path": req["path"].split("?")[0] + "?pageIndex=1"}
    r1, d1 = call(ctx["args"].rust, page1), call(ctx["args"].django, page1)
    if not diff(norm(r1["json"]), norm(rs["json"])) and not diff(norm(d1["json"]), norm(r1["json"])):
        return f"{edge}: Rust serves page 1 (identical to Django's page 1); Django sliced from the end"
    return None


PROFILE_LISTS = ("interest_groups", "role_verification")  # Rust: link order; Django: no ORDER BY
UNORDERED = {"own:ig-edit/": None, "user-profile/muid": PROFILE_LISTS, "own:user-profile/": PROFILE_LISTS,
             "own:edit": ("communities",), "edit:communities": ("communities",), "edit:valid": ("communities",),
             "edit:form": ("communities",)}


def r_b21(req, dj, rs, diffs, ctx):
    if req["name"] not in UNORDERED or dj["status"] != 200 or rs["status"] != 200:
        return None
    keys = UNORDERED[req["name"]]
    if any(d["path"].startswith("<") for d in diffs):
        return None

    def split(res):
        r = res["json"]["response"]
        if keys is None:
            return [r], None
        return [r.get(k, []) for k in keys], {k: v for k, v in r.items() if k not in keys}

    (lists_a, rest_a), (lists_b, rest_b) = split(dj), split(rs)
    for a, b in zip(lists_a, lists_b):
        if collections.Counter(map(canon, norm(a))) != collections.Counter(map(canon, norm(b))):
            return None
    if diff(norm(rest_a), norm(rest_b)):
        return None
    return f"same {', '.join(keys or ['interest groups'])}; Django's query had no ORDER BY (index order), Rust sorts"


def r_b16(req, dj, rs, diffs, ctx):
    if req["name"] != "badges/muid" or not only_paths(diffs, ".response.completed_tasks"):
        return None
    a, b = dj["json"]["response"]["completed_tasks"], rs["json"]["response"]["completed_tasks"]
    if not set(b) <= set(a) or set(a) == set(b):
        return None
    for title in set(a) - set(b):
        logs = sql(ctx["args"].dj_db, """SELECT COUNT(*), COALESCE(SUM(k.appraiser_approved = 1), 0)
                                        FROM karma_activity_log k
                                        JOIN task_list t ON t.id = k.task_id JOIN user u ON u.id = k.user_id
                                        WHERE u.muid = %s AND t.title = %s""", req["meta"]["muid"], title)
        if int(logs[0][0]) == 0 or int(logs[0][1]) != 0:
            return None
    return "Django showed TFP badges whose only logs are unapproved; Rust shows approved ones"


def r_d1(req, dj, rs, diffs, ctx):
    if dj["status"] != 400 or rs["status"] != 400 or [d["path"] for d in diffs] != [".message.general[0]"]:
        return None
    if diffs[0]["dj"].startswith("JSON parse error - ") and diffs[0]["rs"].startswith("JSON parse error - "):
        return "parser's own wording after 'JSON parse error - '"
    return None


def r_d2(req, dj, rs, diffs, ctx):
    if req["name"] == "unknown-route" and dj["status"] == rs["status"] == 404 and "<non-json>" in dj["json"] \
            and rs["json"].get("statusCode") == 404:
        return "unrouted path: JSON 404 envelope, not Django's HTML page (never reached behind nginx)"
    return None


def r_b12(req, dj, rs, diffs, ctx):
    if req["meta"].get("rule") != "B12" or dj["status"] != 200 or rs["status"] != 400:
        return None
    if (rs["json"].get("response") or {}).get("communities") != ["One or more communities are invalid"]:
        return None
    a = rows_for(ctx["args"].dj_db, "communities", req)
    b = rows_for(ctx["args"].rs_db, "communities", req)
    college = req["body"]["communities"][0]
    if [college, "1"] in a and a.count([college, "1"]) > b.count([college, "1"]):
        return "Django made a verified link to a College sent as a community; Rust refused it"
    return None


def r_b14(req, dj, rs, diffs, ctx):
    if req["meta"].get("rule") != "B14":
        return None
    for d in diffs:
        if d["path"] == ".response.mobile" and d["dj"] == "" and d["rs"] is None:
            continue
        if d["path"] == "<rows:user>" and len(d["dj"]) == len(d["rs"]) == 1:
            x, y = d["dj"][0], d["rs"][0]
            if x[2] == "" and y[2] == "<null>" and x[:2] + x[3:] == y[:2] + y[3:]:
                continue
        return None
    return "cleared mobile stored as NULL, not '' (unique index)"


def r_b22(req, dj, rs, diffs, ctx):
    if req["meta"].get("rule") != "B22" or dj["status"] != 500 or rs["status"] != 400:
        return None
    stored = sql(ctx["args"].dj_db, "SELECT password IS NULL FROM user WHERE id = %s", req["meta"]["user"])
    if stored == [["1"]] and general(rs) == ["Current Password is incorrect"] \
            and not [d for d in diffs if d["path"].startswith("<rows")]:
        return "no password set: Django's check_password(x, None) raised TypeError (500)"
    return None


def r_b25(req, dj, rs, diffs, ctx):
    """B25 (ADR 0014): the new password is stored as typed and must have 8 characters."""
    if req["meta"].get("rule") != "B25":
        return None
    rows = [d for d in diffs if d["path"] == "<rows:password>"]
    if len(rows) != 1:
        return None
    was, now = rows[0]["dj"], rows[0]["rs"]
    short = req["body"]["password"] == "short"
    if short and dj["status"] == 200 and rs["status"] == 400 \
            and (rs["json"].get("response") or {}).get("password") == ["Ensure this field has at least 8 characters."] \
            and "<verifies short>" in was[0][0] and "<verifies old-pass-1>" in now[0][0]:
        return "Django saved a 5-character password; Rust refuses it and keeps the old one"
    if not short and dj["status"] == rs["status"] == 200 and len(diffs) == 1 \
            and "<verifies new-pass-1>" in was[0][0] and "<verifies  new-pass-1 >" in now[0][0]:
        return "Django trimmed the new password; Rust stores it as typed (the padded current one still matched)"
    return None


def r_w2_reg_36(req, dj, rs, diffs, ctx):
    """W2-REG-36: an `email` naming another inbox is refused before any field is checked; only the verified
    change flow moves an account."""
    if req["name"] != "edit:invalid" or dj["status"] != 400 or rs["status"] != 400 or not isinstance(rs["json"], dict):
        return None
    if (rs["json"].get("message") or {}).get("error_code") != "email_change_requires_verification":
        return None
    if [d for d in diffs if d["path"].startswith("<rows")]:
        return None
    return "an email change refused (verified change flow only); Django listed each field's error"


RULES = with_year([("B1", r_b1), ("B2", r_b2), ("B3", r_b3), ("B4", r_b4), ("B5", r_b5), ("B6", r_b6),
                   ("B7", r_b7), ("B12", r_b12), ("B14", r_b14), ("B16", r_b16), ("B20", r_b20), ("B21", r_b21),
                   ("B22", r_b22), ("B25", r_b25), ("D1", r_d1), ("D2", r_d2), ("W2-REG-36", r_w2_reg_36)])

