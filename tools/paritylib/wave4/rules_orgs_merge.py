"""The merge preview, recomputed as `orgs::merge::preview` defines it (README "The merge preview"), and its rule.

- `W3-ORG-3` the dashboard sends `source_org` in the query string; Django read it from the GET body, so a query
  preview is Django's "This field is required." and a body preview is Rust's. Rust's refusals of an unknown code,
  the destination itself and (`W4-ORG-8`) an organisation of another type follow from the stored rows;
- `W4-ORG-5` Rust's `update_summary` is, per relation in `RELATIONS` order (crates/orgs/src/merge/relations.rs),
  the source's rows the merge moves (`update`) and deletes (`delete`), exact counts, at most 100 ids in id order:
  recomputed from the Rust copy for the seed's organisations and from the setup for the write phase's (the setup's
  memberships, `college` rows and the event `orgs_left.event_in` adds).
"""

from __future__ import annotations

from ..core import placeholders, sql
from ..wave3.rules_regions import path_query
from .b_common import fixed
from .orgs_left import LINKS, ORGS
from .rules_answers import general, ok

REQUIRED = [{"source_org": ["This field is required."]}]
UNKNOWN = "An organization with the given code doesn't exist"
SELF = "You can't merge an organization into itself."
OTHER = "You can't merge organizations of different types."
SHOWN = 100
# (table, column, preview model, preview field, kind): kind "move", "one", "college", or the column a source row
# must not share with a destination row ("user_id" for memberships), as in `RELATIONS`
RELATIONS = (
    ("user_organization_link", "org_id", "userorganizationlink", "org", "user_id"),
    ("college", "org_id", "college", "org", "college"), ("org_discord_link", "org_id", "orgdiscordlink", "org", "one"),
    ("org_karma_log", "org_id", "orgkarmalog", "org", "move"),
    ("unverified_organization", "org_id", "unverifiedorganization", "org", "move"),
    ("enabler_campus_note", "campus_id", "enablercampusnote", "campus", "move"),
    ("college_showcase", "org_id", "collegeshowcase", "org", "one"),
    ("campus_ig_chapter", "org_id", "campusigchapter", "org", "ig_id"),
    ("campus_social_link", "org_id", "campussociallink", "org", "platform"),
    ("learning_circle", "org_id", "learningcircle", "org", "move"), ("task_list", "org_id", "tasklist", "org", "move"),
    ("hackathon", "org_id", "hackathon", "org", "move"),
    ("launchpad_user_college_link", "college_id", "launchpadusercollegelink", "college", "move"),
    ("events", "scope_org_id", "event", "scope_org", "move"),
    ("events", "organiser_org_id", "event", "organiser_org", "move"),
    ("ig_opportunity", "org_id", "igopportunity", "org", "move"),
    ("user_mentor", "org_id", "usermentor", "org", "move"),
    ("mentor_application", "org_id", "mentorapplication", "org", "move"),
    ("problem_statement", "community_id", "problemstatement", "community", "move"),
    ("company", "org_id", "company", "org", "move"),
    ("company_collaboration", "target_org_id", "collaboration", "target_org_id", "move"),
    ("orgbot_channel", "org_id", "orgbot_channel", "org_id", "move"),
    ("orgbot_tasks", "org_id", "orgbot_tasks", "org_id", "move"))
UOL, COLLEGE, SCOPE, ORGANISER = 0, 1, 13, 14


def lines(rows: dict[int, list[tuple]], src: str, dst: str, dest_is_college: bool) -> list[dict]:
    """The summary of merging `src` into `dst`; `rows[i]` are relation i's `(id, organisation, key)` rows."""
    out = []
    for i, (_, _, model, field, kind) in enumerate(RELATIONS):
        mine = sorted(r for r in rows.get(i, []) if r[1] == src)
        theirs = [r for r in rows.get(i, []) if r[1] == dst]
        if kind == "move":
            dropped = []
        elif kind == "college" and not dest_is_college:
            dropped = mine
        elif kind in ("one", "college"):
            dropped = mine if theirs else []
        else:
            dropped = [r for r in mine if r[2] in {t[2] for t in theirs}]
        for action, part in (("update", [r for r in mine if r not in dropped]), ("delete", dropped)):
            if part:
                out.append({"model": model, "field_name": field, "count": len(part), "action": action,
                            "instance_ids": [r[0] for r in part][:SHOWN]})
    return out


def db_rows(db: str, src: str, dst: str) -> dict[int, list[tuple]]:
    """Every relation's rows naming either organisation, from `db`."""
    out = {}
    for i, (table, column, _, _, kind) in enumerate(RELATIONS):
        key = kind if kind not in ("move", "one", "college") else "''"
        found = sql(db, f"SELECT CAST(id AS CHAR), `{column}`, {key} FROM `{table}` WHERE `{column}` IN "
                        f"({placeholders(2)})", src, dst)
        out[i] = [tuple(r) for r in found]
    return out


def setup_rows(fx: dict, seed: int) -> dict[int, list[tuple]]:
    """The relations' rows `setup_og` (and the first write's event) adds for the seed's organisations."""
    ids = fx["ids"]
    rows: dict[int, list[tuple]] = {UOL: [], COLLEGE: []}
    for key, (n, org, _) in LINKS.items():
        rows[UOL].append((fixed(seed, "og", f"uol-{key}"), ids[org], fx["m"][n][0]))
    for key, kind in ORGS.items():
        if kind == "College":
            rows[COLLEGE].append((fixed(seed, "og", f"college-{key}"), ids[key], ""))
    event = fixed(seed, "og", "event")
    rows[SCOPE] = rows[ORGANISER] = [(event, ids["ogsrc"], "")]
    return rows


def organisation(db: str, code: str) -> list[str] | None:
    """[id, code, org_type] of the organisation a code names (compared as the collation compares)."""
    found = sql(db, "SELECT id, code, org_type FROM organization WHERE code = %s ORDER BY id LIMIT 1", code)
    return found[0] if found else None


def write_side(fx: dict, seed: int, code: str) -> list[str] | None:
    """[id, code, org_type] of a setup organisation by code (the rows are gone at replay time)."""
    for key, kind in ORGS.items():
        if fx["codes"][key].lower() == code.lower():
            return [fx["ids"][key], fx["codes"][key], kind]
    return None


def r_preview(req, dj, rs, diffs, ctx):
    name, fx, seed = req["name"].removeprefix("og:"), req["meta"]["fx"], req["meta"]["seed"]
    db = ctx["args"].dj_db  # the read phase's seed rows (rules_orgs.seed_db)
    if req["method"] != "GET" or not name.startswith(("preview", "w preview")):
        return None
    path, q = path_query(req)
    written = name.startswith("w ")
    if written:
        dst = [fx["ids"]["ogdst"], fx["codes"]["ogdst"], ORGS["ogdst"]]
        side = lambda code: write_side(fx, seed, code)  # noqa: E731
    else:
        dst = organisation(db, fx["dst"][1])
        side = lambda code: organisation(db, code)  # noqa: E731
    if dst is None or not path.rstrip("/").endswith(dst[0]):
        return None
    if name.endswith("preview body"):
        fine = ("source_org" not in q and (req.get("body") or {}).get("source_org") and ok(dj) is not None
                and rs["status"] == 400 and general(rs) == REQUIRED)
        return "W3-ORG-3: the source comes in the query string" if fine else None
    if "source_org" not in q or dj["status"] != 400 or general(dj) != REQUIRED:
        return None
    src = side(q["source_org"])
    if src is None:
        text = UNKNOWN
    elif src[0] == dst[0]:
        text = SELF
    elif src[2].lower() != dst[2].lower():
        text = OTHER
    else:
        rows = setup_rows(fx, seed) if written else db_rows(db, src[0], dst[0])
        want = {"update_summary": lines(rows, src[0], dst[0], dst[2] == "College"), "source_org": src[1]}
        fine = ok(rs) == want and general(rs) == []
        return "W3-ORG-3: the query's source; W4-ORG-5: what moves and what goes" if fine else None
    fine = rs["status"] == 400 and general(rs) == [{"source_org": [text]}]
    code = "W3-ORG-3, W4-ORG-8" if text == OTHER else "W3-ORG-3"
    return f"{code}: the query's source, refused: {text}" if fine else None


RULES = (("W3-ORG-3/W4-ORG-5", r_preview),)
