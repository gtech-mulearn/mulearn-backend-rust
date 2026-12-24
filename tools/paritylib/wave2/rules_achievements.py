"""Wave 2 rules for the achievement cases (`achievements`): the lists' order and media links (W2-IGA-37, -40,
-48), the marks of another user's holdings (W2-IGA-67), the issued log's search (W2-IGA-23), and the writes
Rust refuses or makes otherwise, which run last in each seed (W2-IGA-24 to -47, Q9 to Q14). A refusal is
intended only when Rust's copy kept its rows.
"""

from __future__ import annotations

from ..core import canon, general, norm
from ..wave1.oracle import response
from .rules import NO_CHANGE, rows

MEDIA = "/muback-media/"
IN_USE = "This achievement is in use (holders: {n}) and cannot be deleted."
FILE_TYPES = "Invalid file type. Allowed: jpg, jpeg, png, gif, webp"
TYPES = "Invalid rule_type '{t}'. Valid choices: milestone, event, task_completion"
NOT_SELF = "You cannot issue or revoke your own achievements"
NOT_ISSUER = "VC URL must be a credential link from the issuer"
CHECKS = ("ach_catalog", "ach_rules", "ach_holdings", "ach_grants", "ach_audits")


def case(req: dict) -> str:
    return req["name"].removeprefix("a:")


def kept(diffs: list[dict]) -> bool:
    """Rust's copy changed none of the checked rows."""
    return all(rows(diffs, c)[1] == NO_CHANGE for c in CHECKS)


def rows_only(diffs: list[dict]) -> bool:
    return all(d["path"].startswith("<rows:") for d in diffs)


def says(res: dict, status: int, text: str) -> bool:
    return res["status"] == status and general(res) == [text]


def media_path(row: dict) -> dict:
    """A row with its icon link cut to the media path: Django's carries the request's host, Rust's the
    configured one (W2-IGA-40)."""
    url, icon = row.get("icon_url"), row.get("icon") or ""
    if isinstance(url, str) and icon and not icon.startswith(("http://", "https://")) and url.endswith(MEDIA + icon):
        return {**row, "icon_url": MEDIA + icon}
    return row


def same(a: list, b: list) -> bool:
    return sorted(canon(norm(r)) for r in a) == sorted(canon(norm(r)) for r in b)


# case -> (the key Rust's rows are sorted by, keys only Django's rows hold)
LISTS = {"list": (("name", "id"), ()), "list-marked": (("name", "id"), ()), "list-marked-own": (("name", "id"), ()),
         "rules": (("created_at", "id"), ()), "public": ((), ("user_id",))}


def ordered(rows_: list, order: tuple) -> bool:
    return rows_ == sorted(rows_, key=lambda r: tuple(str(r[k]).casefold() for k in order))


def r_lists(req, dj, rs, diffs, ctx):
    """W2-IGA-37: `list/` is by name and `rules/` by creation; Django's were unordered. W2-IGA-40: a stored
    icon's link has the configured host. W2-IGA-48: the public list leaves out `user_id`."""
    spec = LISTS.get(case(req))
    if spec is None or dj["status"] != 200 or rs["status"] != 200 or dj["json"].get("message") != rs["json"].get("message"):
        return None
    order, dropped = spec
    a = [media_path({k: v for k, v in r.items() if k not in dropped}) for r in response(dj)]
    b = [media_path(r) for r in response(rs)]
    if not same(a, b) or (order and not ordered(b, order)):
        return None
    if case(req) == "public":
        return "the same holdings, by issue time, without user_id"
    return f"the same {len(b)} rows, by {' and '.join(order)}, with media links on the configured host"


def r_marks(req, dj, rs, diffs, ctx):
    """W2-IGA-67: `list/?user_id=` marks another user's holdings only on a public profile (an achievement
    manager's view and one's own excepted); Django marked a private profile's for any caller."""
    if case(req) != "list-marked-private" or dj["status"] != 200 or rs["status"] != 200:
        return None
    a, b = response(dj), [media_path(r) for r in response(rs)]
    held = sum(bool(r.get("has_achievement")) for r in a)
    if not held or any(r.get("has_achievement") for r in b) or not ordered(b, ("name", "id")):
        return None
    if not same([media_path({**r, "has_achievement": False}) for r in a], b):
        return None
    return f"{held} holdings of a private profile left unmarked"


def r_search(req, dj, rs, diffs, ctx):
    """W2-IGA-23: the issued log searches the user's full name; Django searched `first_name`, which does not
    exist, so every search failed."""
    if case(req) != "issued-search" or dj["status"] != 500 or rs["status"] != 200:
        return None
    data = response(rs).get("data") if isinstance(response(rs), dict) else None
    seed = req["meta"]["seed"]
    if data and all(r["achievement_name"].startswith(f"PW2A{seed} ") for r in data):
        return f"{len(data)} rows found"
    return None


def r_private(req, dj, rs, diffs, ctx):
    """W2-IGA-48 (Q14): a private profile's achievements read as an unknown user's."""
    if case(req) == "public-private" and dj["status"] == 200 and says(rs, 400, "An unexpected error occurred."):
        return "the profile is private"
    return None


# case -> (code, Rust's status, Rust's message, what Django did instead)
REFUSED = {
    "vc-foreign": ("W2-IGA-39", 400, NOT_ISSUER, "took a link from any host"),
    "manual-self": ("W2-IGA-47", 403, NOT_SELF, "issued the Admin's own achievement"),
    "rule-streak": ("W2-IGA-32", 400, TYPES.format(t="streak"), "created a rule no data feeds"),
    "rule-not-object": ("W2-IGA-30", 400, "conditions must be a JSON object.", "created a rule with text conditions"),
    "rule-no-achievement": ("W2-IGA-29", 400, "Achievement not found", "failed on the key"),
    "create-svg": ("W2-IGA-46", 400, FILE_TYPES, "stored an SVG icon"),
    "delete-held": ("W2-IGA-36", 400, IN_USE.format(n=3), "deleted the achievement and its holdings"),
    "update-is-active": ("W2-IGA-24", 200, "Achievement updated successfully", "refused the dashboard's is_active"),
}


def r_refused(code: str):
    def rule(req, dj, rs, diffs, ctx):
        name = case(req)
        if name not in REFUSED or REFUSED[name][0] != code:
            return None
        _, status, text, instead = REFUSED[name]
        if not says(rs, status, text) or dj["status"] == rs["status"] and dj["json"] == rs["json"]:
            return None
        if status == 200:
            return f"Rust edited the achievement; Django {instead}" if dj["status"] == 400 else None
        return f"Rust refused; Django {instead}" if kept(diffs) else None
    return rule


def r_unknown_field(req, dj, rs, diffs, ctx):
    """W2-IGA-27: audit columns are not writable."""
    if case(req) != "update-unknown" or not kept(diffs):
        return None
    if says(rs, 400, "Invalid Data") and response(rs) == {"created_by": ["Unknown field."]} and dj["status"] == 200:
        return "created_by refused; Django rewrote it"
    return None


def r_form_tags(req, dj, rs, diffs, ctx):
    """W2-IGA-25: a form's tags are read once; Django stored a list holding the JSON text."""
    if case(req) != "update-form-tags" or not rows_only(diffs):
        return None
    a, b = rows(diffs, "ach_catalog")
    # Rows come through the mysql client, which prints a backslash doubled.
    dj_tags = a["added"][0][4].replace("\\\\", "\\") if len(a["added"]) == 1 else None
    if len(b["added"]) == 1 and b["added"][0][4] == '["b"]' and dj_tags == '["[\\"b\\"]"]':
        return "tags stored as the list sent"
    return None


def r_manual_vc(req, dj, rs, diffs, ctx):
    """W2-IGA-35 (Q10): manual issue grants an achievement with a credential, so its holder claims it."""
    if case(req) != "manual-vc" or dj["status"] != 200 or rs["status"] != 200:
        return None
    if general(rs)[0].startswith("Eligibility granted for") and rows(diffs, "ach_grants")[1]["added"] \
            and not rows(diffs, "ach_holdings")[1]["added"]:
        return "granted, not issued"
    return None


def r_bulk_self(req, dj, rs, diffs, ctx):
    """W2-IGA-47 (Q13): a bulk row naming the Admin is refused."""
    if case(req) != "bulk-self" or dj["status"] != 200 or rs["status"] != 200 or not kept(diffs):
        return None
    out = response(rs)
    failed = out.get("failed_rows") if isinstance(out, dict) else None
    if failed and [r["reason"] for r in failed] == [NOT_SELF] and response(dj).get("success_count") == 1:
        return "the Admin's own row refused"
    return None


def r_activate(req, dj, rs, diffs, ctx):
    """W2-IGA-31: activating a rule turns the achievement's other rules off."""
    if case(req) != "rule-activate-second" or dj["json"] != rs["json"] or not rows_only(diffs):
        return None
    a, b = rows(diffs, "ach_rules")
    off = [r for r in b["added"] if r[4] == "0"]
    if off and all(r[4] == "1" for r in a["added"]) and len(b["added"]) == len(a["added"]) + len(off):
        return f"{len(off)} other rule(s) turned off"
    return None


def r_long(req, dj, rs, diffs, ctx):
    """W2-IGA-26: column limits are checked; Django's insert failed."""
    if case(req) != "create-long" or dj["status"] != 500 or not kept(diffs):
        return None
    if says(rs, 400, "Invalid Data") and list(response(rs)) == ["name"]:
        return "a name over 75 characters refused"
    return None


RULES = [("W2-IGA-37", r_lists), ("W2-IGA-67", r_marks), ("W2-IGA-23", r_search), ("W2-IGA-48", r_private),
         ("W2-IGA-27", r_unknown_field), ("W2-IGA-25", r_form_tags), ("W2-IGA-35", r_manual_vc),
         ("W2-IGA-47", r_bulk_self), ("W2-IGA-31", r_activate), ("W2-IGA-26", r_long)] \
    + [(code, r_refused(code)) for code in sorted({r[0] for r in REFUSED.values()})]
