"""Wave 4a rules: project writes (`pj:w`), on the projects `setup_projects` made for a real owner.

The write phase's rows are gone after each seed (`forget_projects`), so these check the answers, the recorded row
changes (`pj`) and the fixtures:
- `refused` a write Rust refuses with its documented answer, changing no checked row, where Django made the change
  the rule names: an untitled create (`W4-PRJ-7`), a create with a script link (`W4-PRJ-13`), a stranger's edit or
  delete of the owner's project (`W4-PRJ-10`), a vote on one's own project (`W4-PRJ-6`), a stranger's vote, comment
  or read on a draft (`W4-PRJ-11`), a comment over 2000 characters (`W4-PRJ-5`);
- `W4-PRJ-6` a member leaving the project: Rust removes exactly that member row where Django refused;
- `W4-PRJ-5` the project's owner deleting a comment on it: Rust removes exactly that comment where Django refused;
  a comment edit naming another project keeps the comment where it was, so the author's later delete removes it
  there;
- `W4-PRJ-14` an edit sending only an image: Rust stores it in place of the project's one image (same count, so the
  later delete matches) where Django refused the field;
- `W4-PRJ-2` a create repeating a skill: Rust's project with the skill once, the same rows as Django's 500 left;
- `lists` the owner's and the member's lists afterwards: Django's, without what Rust refused to make (`W4-PRJ-7`,
  `W4-PRJ-13`) or lets the viewer see (`W4-PRJ-11`) or what the member left (`W4-PRJ-6`), each project without the
  votes, comments and members Rust refused or removed, plus the project Django let a stranger delete (`W4-PRJ-10`),
  in Rust's order (newest first, then id); the files as `files` allows;
- `files` any other write-phase answer both servers gave with a 200 and the same rows: alike but for the names of the
  files this run uploaded (`W4-PRJ-12`: Rust stores `projects/<logos|images>/<uuid>.png`, Django the client's name)
  and the order of a project's children (`W4-PRJ-16`).
`settle` and `project_why` also serve the read phase's rules (`rules_projects`).
"""

from __future__ import annotations

import re

from .common import fixed
from .rules_answers import canon, delta, django_failed, envelope_only, mark_of, ok, rows_of, rs_unchanged_dj_changed
from .rules_answers import general, says, unmasked

LINK = "Enter a full link starting with https:// (e.g. https://github.com/you/project)."
UUID = r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"
# A file this run uploaded (`projects.big_png`): Rust's own name (W4-PRJ-12), or the client's `w4a<seed>-<name>.png`
# Django keeps (with `_` and 7 characters when the name is taken).
UPLOAD = re.compile(rf"^(/muback-media/projects/(?:logos|images)/)(?:{UUID}|w4a\d-[a-z]+(?:_[A-Za-z0-9]{{7}})?)\.png$")
SERVER_NAMED = re.compile(rf"^/muback-media/projects/(?:logos|images)/{UUID}\.png$")
CHILDREN = ("images", "links", "skills", "members", "votes", "comments")


def settle(v, sort: bool = True):
    """`v` with each uploaded file as `<upload>.png` and (`sort`) a project's children in one order."""
    if isinstance(v, dict):
        out = {k: settle(x, sort) for k, x in v.items()}
        if sort and all(isinstance(out.get(k), list) for k in CHILDREN):
            out.update({k: sorted(out[k], key=canon) for k in CHILDREN})
        return out
    if isinstance(v, list):
        return [settle(x, sort) for x in v]
    return UPLOAD.sub(r"\1<upload>.png", v) if isinstance(v, str) else v


def texts(v):
    if isinstance(v, dict):
        v = list(v.values())
    if isinstance(v, list):
        for x in v:
            yield from texts(x)
    elif isinstance(v, str):
        yield v


def project_why(theirs, got, masked: bool) -> set[str] | None:
    """The bugs that explain how two answers naming projects differ, or None when anything else differs: the names
    of the files Rust stored (W4-PRJ-12) and the order of a project's children (W4-PRJ-16). `masked`: the answers
    hold ids and times each server made (common.NEW), which are left out."""
    if masked:
        theirs, got = unmasked(theirs), unmasked(got)
    if settle(theirs) != settle(got):
        return None
    why = {"W4-PRJ-12"} if any(SERVER_NAMED.match(t) for t in texts(got)) else set()
    return why | ({"W4-PRJ-16"} if settle(theirs, sort=False) != settle(got, sort=False) else set())


def reason(why: set[str], text: str) -> str:
    return f"{'; '.join(sorted(why))}: {text}"


def fx_of(req: dict) -> dict:
    return req["meta"]["fx"]


def caller(req: dict) -> str | None:
    return req["meta"]["user"]


def uid(fx: dict, who: str) -> str:
    return fx[who][0]


def form_has(req: dict, text: bytes) -> bool:
    data = req.get("body")
    return isinstance(data, bytes) and text in data


def json_of(req: dict) -> dict:
    data = req.get("body")
    return data if isinstance(data, dict) else {}


def dj_rows(diffs: list[dict], kind: str) -> tuple[list, list]:
    got = delta(diffs, "pj")
    return rows_of(got[0], kind) if got else ([], [])


def project_title(req: dict, key: str) -> str:
    """A setup project's title in the write phase: `pub` is renamed by `w edit`, the phase's first write on it."""
    return f"{mark_of(req)} pub edited" if key == "pub" else f"{mark_of(req)} {key} project"


# name -> (bug, Rust's status, Rust's message, the request is what the rule says, Django's change is the one named)
REFUSALS = {
    "pj:w create no title": (
        "W4-PRJ-7", 400, {"title": ["This field is required."]},
        lambda req, fx: not form_has(req, b'name="title"'),
        lambda req, fx, diffs: [r[1] for r in dj_rows(diffs, "p")[0]] == [""]),
    "pj:w create js link": (
        "W4-PRJ-13", 400, {"links_json": [LINK]},
        lambda req, fx: form_has(req, b"javascript:"),
        lambda req, fx, diffs: [r[1] for r in dj_rows(diffs, "link")[0]] == [f"{mark_of(req)} js link"]),
    "pj:w edit by stranger": (
        "W4-PRJ-10", 403, "only the project owner can edit the project",
        lambda req, fx: caller(req) == uid(fx, "stranger") and fx["ids"]["victim"] in req["path"],
        lambda req, fx, diffs: [r[1] for r in dj_rows(diffs, "p")[1]] == [project_title(req, "victim")]),
    "pj:w delete by stranger": (
        "W4-PRJ-10", 403, "only the project owner or an admin can delete the project",
        lambda req, fx: caller(req) == uid(fx, "stranger") and fx["ids"]["victim"] in req["path"],
        lambda req, fx, diffs: len(dj_rows(diffs, "p")[1]) == 1 and not dj_rows(diffs, "p")[0]),
    "pj:w vote own": (
        "W4-PRJ-6", 400, "you cannot vote on your own project",
        lambda req, fx: caller(req) == uid(fx, "owner") and json_of(req).get("project") == fx["ids"]["pub"],
        lambda req, fx, diffs: dj_rows(diffs, "vote")[0] == [
            ["vote", project_title(req, "pub"), f"{uid(fx, 'owner')}|upvote"]]),
    "pj:w vote draft": (
        "W4-PRJ-11", 400, "project not found",
        lambda req, fx: caller(req) == uid(fx, "stranger") and json_of(req).get("project") == fx["ids"]["draft"],
        lambda req, fx, diffs: [r[1] for r in dj_rows(diffs, "vote")[0]] == [project_title(req, "draft")]),
    "pj:w comment draft": (
        "W4-PRJ-11", 400, None,
        lambda req, fx: caller(req) == uid(fx, "stranger") and json_of(req).get("project") == fx["ids"]["draft"],
        lambda req, fx, diffs: [r[1] for r in dj_rows(diffs, "comment")[0]] == [project_title(req, "draft")]),
    "pj:w comment long": (
        "W4-PRJ-5", 400, {"comment": ["Ensure this field has no more than 2000 characters."]},
        lambda req, fx: len(json_of(req).get("comment", "")) > 2000,
        lambda req, fx, diffs: [r[2].rsplit("|", 1)[1] for r in dj_rows(diffs, "comment")[0]] == [
            str(len(json_of(req)["comment"]))]),
}


def r_refused(req, dj, rs, diffs, ctx):
    name = req["name"]
    if name == "pj:w detail draft stranger":
        fx, theirs = fx_of(req), (ok(dj) or {}).get("Project") or {}
        fine = (caller(req) == uid(fx, "stranger") and fx["ids"]["draft"] in req["path"]
                and theirs.get("title") == project_title(req, "draft") and theirs.get("status") == "draft"
                and says(rs, 400, "project not found") and envelope_only(diffs) and delta(diffs, "pj") is None)
        return "W4-PRJ-11" if fine else None
    if name not in REFUSALS:
        return None
    bug, status, text, asked, made = REFUSALS[name]
    fx = fx_of(req)
    if text is None:  # DRF's words for a primary key the caller may not use
        text = {"project": [f'Invalid pk "{fx["ids"]["draft"]}" - object does not exist.']}
    fine = (asked(req, fx) and dj["status"] == 200 and says(rs, status, text) and envelope_only(diffs)
            and rs_unchanged_dj_changed(diffs, "pj") and made(req, fx, diffs))
    return f"{bug}: Rust refuses and changes nothing" if fine else None


def r_member_leaves(req, dj, rs, diffs, ctx):
    if req["name"] != "pj:w member leaves":
        return None
    fx, seed = fx_of(req), req["meta"]["seed"]
    got = delta(diffs, "pj")
    member = uid(fx, "member")
    fine = (caller(req) == member and req["path"].endswith(f"{fx['ids']['draft']}/members/"
                                                            f"{fixed(seed, 'pj', 'm_member_draft')}/")
            and says(dj, 400, "only the project owner can remove members") and says(rs, 200, "Member removed")
            and envelope_only(diffs) and got is not None and got[0] == {"added": [], "removed": []}
            and got[1] == {"added": [], "removed": [["member", project_title(req, "draft"), f"{member}|-|dev"]]})
    return "W4-PRJ-6: a member may remove themself" if fine else None


def comment_rows(change: dict, key: str) -> list:
    return [r for r in change[key] if r[0] == "comment"]


def r_comments(req, dj, rs, diffs, ctx):
    name = req["name"]
    if name not in ("pj:w comment delete by owner", "pj:w comment edit move", "pj:w comment delete by author"):
        return None
    fx, t = fx_of(req), mark_of(req)
    got = delta(diffs, "pj")
    if got is None:
        return None
    theirs, mine = got
    pub, draft = project_title(req, "pub"), project_title(req, "draft")
    author, moved = uid(fx, "commenter"), f"{t} moved"
    if name == "pj:w comment delete by owner":
        gone = comment_rows(mine, "removed")
        fine = (caller(req) == uid(fx, "owner") and fx["ids"]["c_commenter2"] in req["path"]
                and says(dj, 400, "comment not found or not owned") and says(rs, 200, "comment deleted successfully")
                and envelope_only(diffs) and theirs == {"added": [], "removed": []} and not mine["added"]
                and len(mine["removed"]) == 1 and len(gone) == 1 and gone[0][1] == pub
                and gone[0][2].startswith(f"{uid(fx, 'commenter2')}|{t} comment by commenter2|"))
        return "W4-PRJ-5: the project's owner may delete a comment on it" if fine else None
    if name == "pj:w comment edit move":
        dj_c, rs_c = (ok(dj) or {}).get("Comment") or {}, (ok(rs) or {}).get("Comment") or {}
        paths = {d["path"] for d in diffs if not d["path"].startswith("<rows:")}
        fine = (json_of(req).get("project") == fx["ids"]["draft"] and paths == {".response.Comment.project"}
                and dj_c.get("project") == fx["ids"]["draft"] and rs_c.get("project") == fx["ids"]["pub"]
                and rs_c.get("comment") == moved == dj_c.get("comment")
                and [r[1] for r in comment_rows(theirs, "added")] == [draft]
                and [r[1] for r in comment_rows(mine, "added")] == [pub]
                and comment_rows(mine, "added")[0][2].startswith(f"{author}|{moved}|")
                and [r[1] for r in comment_rows(mine, "removed")] == [pub])
        return "W4-PRJ-5: an edit cannot move a comment" if fine else None
    # The author deletes the comment: Django's sits on the draft it moved it to, Rust's on the project it was on.
    tail_of = lambda rows: [r[2] for r in rows]  # noqa: E731
    done = "comment deleted successfully"
    fine = (caller(req) == author and says(dj, 200, done) and says(rs, 200, done)
            and all(d["path"].startswith("<rows:") for d in diffs)
            and not theirs["added"] and not mine["added"] and tail_of(theirs["removed"]) == tail_of(mine["removed"])
            and [r[1] for r in theirs["removed"]] == [draft] and [r[1] for r in mine["removed"]] == [pub]
            and tail_of(mine["removed"])[0].startswith(f"{author}|{moved}|"))
    return "W4-PRJ-5: the comment is deleted where it stayed" if fine else None


def r_dup_skills(req, dj, rs, diffs, ctx):
    if req["name"] != "pj:w create dup skills":
        return None
    fx, p = fx_of(req), (ok(rs) or {}).get("Project") or {}
    fine = (django_failed(dj) and general(rs) == [] and delta(diffs, "pj") is None and envelope_only(diffs)
            and p.get("title") == f"{mark_of(req)} dup skills" and p.get("created_by_id") == uid(fx, "owner")
            and [s["id"] for s in p.get("skills", [])] == fx["skills"][:1]
            and unmasked(p.get("links")) == [{"label": "Repo", "url": "https://github.com/mulearn/new", "position": 0}])
    return "W4-PRJ-2: a repeated skill counts once" if fine else None


def kept_children(item: dict, fx: dict, t: str) -> dict:
    """Django's item without the votes, comments and members Rust refused or removed: the owner's own vote
    (W4-PRJ-6), a stranger's vote and comment on the draft (W4-PRJ-11), a comment over 2000 characters and the one the
    project's owner deleted (W4-PRJ-5), the member who left the draft (W4-PRJ-6)."""
    owner, stranger, member, c2 = uid(fx, "owner"), uid(fx, "stranger"), uid(fx, "member"), uid(fx, "commenter2")
    draft, pub = item["id"] == fx["ids"]["draft"], item["id"] == fx["ids"]["pub"]
    votes = [v for v in item["votes"] if not (v["user_id"] == owner or (draft and v["user_id"] == stranger))]
    comments = [c for c in item["comments"] if not ((draft and c["user_id"] == stranger) or len(c["comment"]) > 2000
                                                     or (pub and c["user_id"] == c2 and c["comment"].startswith(t)))]
    members = [m for m in item["members"] if not (draft and m["user_id"] == member)]
    return {**item, "votes": votes, "comments": comments, "members": members}


LISTS = {"pj:w list mine": "owner", "pj:w list owner's": "stranger", "pj:w list owner's drafts": "stranger",
         "pj:w list member's own": "member"}


def r_lists(req, dj, rs, diffs, ctx):
    name = req["name"]
    if name not in LISTS:
        return None
    fx, t = fx_of(req), mark_of(req)
    if caller(req) != uid(fx, LISTS[name]):
        return None
    theirs, got = ok(dj), ok(rs)
    if theirs is None or got is None:
        return None
    dj_items, rs_items = theirs["data"]["Projects"], got["data"]["Projects"]
    refused = {"", f"{t} js link"}
    if name == "pj:w list owner's drafts":
        hidden = all(p["status"] == "draft" and p["created_by_id"] == uid(fx, "owner") for p in dj_items)
        kept = [] if hidden else None
    elif name == "pj:w list member's own":
        kept = [p for p in dj_items if p["id"] != fx["ids"]["draft"]]
    else:
        kept = [p for p in dj_items if p["title"] not in refused]
    if kept is None:
        return None
    victim = [p for p in rs_items if p["id"] == fx["ids"]["victim"]]
    if name in ("pj:w list mine", "pj:w list owner's"):
        if len(victim) != 1 or victim[0]["title"] != project_title(req, "victim") or victim[0]["status"] != "published":
            return None
    elif victim:
        return None
    rest = [p for p in rs_items if p["id"] != fx["ids"]["victim"]]
    ordered = sorted(sorted(rs_items, key=lambda p: p["id"]), key=lambda p: p["created_at"], reverse=True)
    why = project_why([kept_children(p, fx, t) for p in kept], rest, masked=True)
    if why is None or ordered != rs_items or got["pagination"]["count"] != len(rs_items) \
            or theirs["pagination"]["count"] != len(dj_items):
        return None
    return reason({"W4-PRJ-5-6-7-10-11-13"} | why, "the list after the writes Rust refused or allowed")


def r_edit_images(req, dj, rs, diffs, ctx):
    if req["name"] != "pj:w edit images":
        return None
    fx, got = fx_of(req), (ok(rs) or {}).get("Project") or {}
    images = [i.get("image", "") for i in got.get("images", [])]
    fine = (caller(req) == uid(fx, "owner") and fx["ids"]["del"] in req["path"] and form_has(req, b'name="images"')
            and says(dj, 400, {"images": ["Unknown field."]}) and rs["status"] == 200
            and got.get("title") == project_title(req, "del") and len(images) == 1 and SERVER_NAMED.match(images[0])
            and delta(diffs, "pj") is None)
    return "W4-PRJ-14: Rust takes the edit's image in place of the old one; Django refused the field" if fine else None


def r_files(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("pj:w ") or dj["status"] != 200 or rs["status"] != 200:
        return None
    why = project_why(dj["json"], rs["json"], masked=True)
    fine = bool(why) and delta(diffs, "pj") is None
    return reason(why, "the same answer and rows") if fine else None


RULES = (("refused", r_refused), ("W4-PRJ-6", r_member_leaves), ("W4-PRJ-5", r_comments),
         ("W4-PRJ-2-dup", r_dup_skills), ("W4-PRJ-14", r_edit_images), ("lists", r_lists), ("files", r_files))
