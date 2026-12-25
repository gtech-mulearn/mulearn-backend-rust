"""INTENDED rules for wave 4b's `co:` write phase (companies part 1, `companies_core_writes`). The setup's rows are
gone at replay time, so these rebuild what Rust should have done from the request bodies, the setup tables
(`companies_core`) and Django's row change. Numbers the README marks confidential are named, never described.

- `r_refused` (table `REFUSED`): Rust refuses, writes nothing, with the text the table names; the caller and the
  value the body sends are checked against the setup: `W4-COM-24` (confidential notes: `w job edit mentor`,
  `w job edit idle`, `w job delete mentor`, `w job delete idle`, `w analytics idle`, `w profile idle`,
  `w job detail mentor hidden`, `w applicants mentor`, `w status mentor`); `W4-COM-8` a job that is not listed
  (expired, closed, deleted) is not viewed, applied to, resubmitted or listed for applicants; `W4-COM-30` a
  deactivated company is not verified; `W4-COM-28` (confidential notes); `W4-COM-12` a logo over 2048 characters;
  `W4-COM-11` a string `accept`; `W4-COM-7` a `min_karma` value that is not an integer; `W4-COM-6` a job type or
  application status outside the choices (Django 500), and a lowercase `rejected` without a reason; `W4-COM-19` a
  note over 500 characters (Django 500).
- `r_rows` (`expected`): Rust's row change is Django's with these differences: `W4-COM-31` the slug
  `company`; `W4-COM-10` the verify, reject and reactivate audit rows; `W4-COM-26` (confidential notes); `W4-COM-9`
  deactivation also revokes the pending invitation; `W4-COM-18`, `W4-COM-21` a rename keeps the slug, writes the
  `COMPANY_UPDATE` row and tells every verified, active Admin (each seed Admin once); `W4-COM-4` approval clears
  the revision note.
- `r_lists`, `r_views`, `r_lowercase` (in `rules_companies_lists`): `W4-COM-22` (`w jobs`, `w jobs unordered`,
  `w applicants unordered`) newest first, then by id, the rows Django's but the job Rust refused (`W4-COM-7`);
  `W4-COM-4`, `W4-COM-8`, `W4-COM-24` the public `coacme` jobs (`w public acme jobs`); `W4-COM-4` the co-admin's
  job detail after approval; `W4-COM-2` the dual co-admin's
  company is the newest answered link's; `W4-COM-6` a lowercase job type and unit are stored and echoed canonical;
  `W4-COM-27` (confidential notes: `w view forwarded again`, `w analytics`, `w analytics mentor`).
- `r_nominated`: `D-Q2` (owner default: the Discord role sync goes out on every Mentor link change) a nomination
  by the owner or a co-admin leaves Django's rows exactly, and Rust also sends one `user-role update` for the
  nominee (the member the body names); T2's `rules_mentors_writes.discord` checks the message.
"""

from __future__ import annotations

import re

from ..core import sql
from .b_common import mark, slug
from .common import ACTIVE
from .companies_core import JOBS, LINKS
from .rules_answers import delta, general, ok, same_multiset, says, unchanged
from .rules_companies_lists import r_lists, r_lowercase, r_views
from .rules_mentors_writes import discord

IDLE = "Your mentor account is deactivated. Please contact an administrator."
OWNER_ONLY = "Only the company owner or a co-admin can do this."
JOB_GONE = "Job not found or access denied."
NO_JOB = "Active job not found."
URL = re.compile(r"https?://[^\s/$.?#][^\s]*\Z", re.I)
JOB_TYPES = ("Hybrid", "Full-Time", "Remote", "Part-Time", "Internship", "Gig")
SETTABLE = ("Pending", "In-Review", "Shortlisted", "Interview", "Rejected", "Selected")


def short(req: dict) -> str:
    return req["name"].removeprefix("co:")


def sent(req: dict, key: str):
    return (req.get("body") or {}).get(key)


def expired(key: str) -> bool:
    return JOBS[key][3] is not None and JOBS[key][3] < 0


def not_url(v) -> bool:
    return isinstance(v, str) and not URL.match(v)


# name: (code, body statusCode, field (None: the general text), text or answer of the field, caller, the setup's why)
REFUSED = {
    "w job edit mentor": ("W4-COM-24", 403, None, OWNER_ONLY, "mentor", lambda r: JOBS["edit"][2] == "owner"),
    "w job edit idle": ("W4-COM-24", 403, None, IDLE, "idle", lambda r: True),
    "w job delete mentor": ("W4-COM-24", 403, None, OWNER_ONLY, "mentor", lambda r: JOBS["delm"][2] == "owner"),
    "w job delete idle": ("W4-COM-24", 403, None, IDLE, "idle", lambda r: True),
    "w analytics idle": ("W4-COM-24", 403, None, IDLE, "idle", lambda r: True),
    "w profile idle": ("W4-COM-24", 403, None, IDLE, "idle", lambda r: True),
    "w job detail mentor hidden": ("W4-COM-24", 404, None, JOB_GONE, "mentor",
                                   lambda r: JOBS["rejected"][1] != "Active" and JOBS["rejected"][2] == "owner"),
    "w applicants mentor": ("W4-COM-24", 403, None, OWNER_ONLY, "mentor", lambda r: True),
    "w status mentor": ("W4-COM-24", 403, None, OWNER_ONLY, "mentor", lambda r: True),
    "w view expired": ("W4-COM-8", 404, None, JOB_GONE, None, lambda r: expired("expired")),
    "w apply expired": ("W4-COM-8", 404, None, NO_JOB, "applicant5", lambda r: expired("expired")),
    "w resubmit closed job": ("W4-COM-8", 404, None, NO_JOB, "withdrawn", lambda r: JOBS["closed"][1] == "Closed"),
    "w applicants deleted job": ("W4-COM-8", 404, None, JOB_GONE, "owner", lambda r: JOBS["gone"][4] == 1),
    "w verify deactivated": ("W4-COM-30", 400, None, "This company is deactivated. Reactivate it instead.", "admin",
                             lambda r: True),  # `w deactivate` (r_rows) deactivated coself in both copies
    "w register bad link": ("W4-COM-28", 400, "website_link", ["Enter a valid URL."], "reg2",
                            lambda r: not_url(sent(r, "website_link"))),
    "w apply bad link": ("W4-COM-28", 400, "resume_link", ["Enter a valid URL."], "applicant4",
                         lambda r: not_url(sent(r, "resume_link"))),
    "w profile edit bad logo": ("W4-COM-28", 400, "logo", ["Enter a valid URL."], "owner",
                                lambda r: not_url(sent(r, "logo"))),
    "w profile edit big logo": ("W4-COM-12", 400, "logo", ["Ensure this field has no more than 2048 characters."],
                                "owner", lambda r: len(sent(r, "logo")) > 2048),
    "w respond string false": ("W4-COM-11", 400, "accept", ["Must be a valid boolean."], "stringy",
                               lambda r: isinstance(sent(r, "accept"), str)),
    "w job bad rule": ("W4-COM-7", 400, "rules",
                       [{"rule_value": ["rule_value must be an integer when rule_type is 'min_karma'."]}], "owner",
                       lambda r: not sent(r, "rules")[0]["rule_value"].lstrip("-").isdigit()),
    "w job bad type": ("W4-COM-6", 400, "job_type", None, "owner",
                       lambda r: sent(r, "job_type").lower() not in [t.lower() for t in JOB_TYPES]),
    "w status unknown value": ("W4-COM-6", 400, "status", None, "owner",
                               lambda r: sent(r, "status").lower() not in [t.lower() for t in SETTABLE]),
    "w status lowercase reject": ("W4-COM-6", 400, "rejection_reason",
                                  ["A rejection reason is required when rejecting an application."], "owner",
                                  lambda r: sent(r, "status") == "rejected" and not sent(r, "rejection_reason")),
    "w job changes long note": ("W4-COM-19", 400, None, "Ensure this field has no more than 500 characters.",
                                "owner", lambda r: len(sent(r, "note")) > 500),
}
DJANGO_500 = ("w job bad type", "w status unknown value", "w job changes long note")


def r_refused(req, dj, rs, diffs, ctx):
    name, fx = short(req), req["meta"]["fx"]
    if name not in REFUSED or not unchanged(diffs, "co"):
        return None
    code, status, field, text, who, why = REFUSED[name]
    if (fx[who][0] if who else None) != req["meta"]["user"] or not why(req):
        return None
    if name in DJANGO_500:
        if dj["status"] != 500:
            return None
    elif name != "w job delete idle" and ok(dj) is None:  # that job Django had deleted for the mentor already
        return None
    msg = rs["json"].get("message") if isinstance(rs["json"], dict) else None
    if field is None:
        answer = says(rs, 400, text)
    else:
        want = text if text is not None else [f'"{sent(req, field)}" is not a valid choice.']
        answer = rs["status"] == 400 and msg == {"general": [], field: want}
    if name == "w view expired":
        answer = answer and msg.get("error_code") == "JOB_NOT_FOUND"
    fine = answer and rs["json"].get("statusCode") == status
    return code if fine else None


def audit(action: str, actor: str, subject: str, remarks: str | None) -> list:
    return ["audit", action, actor, subject, f"company/{(remarks or '-')[:80]}"]


def admins(db: str) -> list[str]:
    return [r[0] for r in sql(db, f"""SELECT DISTINCT u.id FROM user_role_link l JOIN `user` u ON u.id = l.user_id
                                     JOIN role r ON r.id = l.role_id WHERE r.title = 'Admins' AND l.verified = 1
                                     AND l.is_active = 1 AND l.revoked_at IS NULL AND {ACTIVE}""")]


def swap(row: list, col: int, part: int, value: str) -> list:
    """`row` with the `part`th '/'-field of column `col` replaced."""
    parts = row[col].split("/")
    parts[part] = value
    return [*row[:col], "/".join(parts), *row[col + 1:]]


def expected(req, fx: dict, seed: int, change: dict, ctx, mine: dict) -> tuple[str, list, list] | None:
    """(code, Rust's added rows, Rust's removed rows) for a write both served, from Django's change (`mine`, Rust's
    change, only for the Admins a rename tells: other areas' setups add and remove Admins during the run)."""
    name, m, added, removed = short(req), mark(seed), list(change["added"]), list(change["removed"])
    admin = fx["admin"][0]
    company = [r for r in added if r[0] == "company"]
    if name == "w register no ascii name":
        if not company or re.search(r"[A-Za-z0-9]", company[0][1]) or not company[0][2].startswith("/"):
            return None
        added[added.index(company[0])] = [*company[0][:2], "company" + company[0][2], *company[0][3:]]
        return "W4-COM-31: the slug `company`", added, removed
    if name in ("w verify", "w reject", "w reactivate"):
        owner, action = {"w verify": ("pendown", "COMPANY_VERIFY"), "w reject": ("rejown", "COMPANY_VERIFY"),
                         "w reactivate": ("deactown", "COMPANY_REACTIVATED")}[name]
        return "W4-COM-10: the lifecycle's audit row", added + [audit(action, admin, fx[owner][0], sent(
            req, "rejection_reason"))], removed
    if name == "w verify adopt":
        if not company or company[0][2].split("/")[2] != fx["orgs"]["coadopt"]:
            return None
        member = [r for r in added if r[0] == "member" and r[2] == fx["orgs"]["coadopt"]]
        if len(member) != 1:
            return None
        added = [r for r in added if r not in (company[0], member[0])]
        added += [swap(company[0], 2, 2, "new"), [*member[0][:2], "new", *member[0][3:]],
                  ["org", company[0][1], "Company", "new", "new"], audit("COMPANY_VERIFY", admin, fx["adoptown"][0],
                                                                         None)]
        return "W4-COM-26", added, removed
    if name == "w deactivate":
        if LINKS["selfinv"][2] != "Pending":
            return None
        own, inv = fx["selfown"][0], fx["selfinv"][0]
        before = ["link", f"{m} co coself", inv, "Pending", f"{own}/-/1/1/{own}"]
        return "W4-COM-9: the pending invitation is revoked too", added + [
            ["link", f"{m} co coself", inv, "Revoked", f"{own}/{own}/1/0/{own}"]], removed + [before]
    if name == "w profile rename":
        if not company or company[0][1] != sent(req, "name"):
            return None
        added[added.index(company[0])] = swap(company[0], 2, 0, f"{slug(seed)}co-coacme")
        text = f'"{sent(req, "name")}" changed its name, legal_name.'
        owner = fx["owner"][0]
        added += [audit("COMPANY_UPDATE", owner, owner, "changed name, legal_name")]
        told = [r for r in mine["added"] if r[0] == "notification" and r[2:] == ["Company Details Changed", text,
                                                                                "company"]]
        whom = [r[1] for r in told]
        if len(set(whom)) != len(whom) or not set(admins(ctx["args"].dj_db)) <= set(whom) or owner in whom:
            return None  # every seed Admin once (the run's other Admins came from other areas' setups)
        added += told
        return "W4-COM-18, W4-COM-21: the slug stays; audited; the Admins are told", added, removed
    if name == "w job approve revised":
        job = [r for r in added if r[0] == "job" and r[1] == f"{m} co job p3"]
        if len(job) != 1 or job[0][2].split("/")[4] != f"{m} co add the stipend":  # `w job changes`' note
            return None
        added[added.index(job[0])] = swap(job[0], 2, 4, "-")
        return "W4-COM-4: approval clears the revision note", added, removed
    return None


def r_rows(req, dj, rs, diffs, ctx):
    got = delta(diffs, "co")
    if got is None or ok(dj) is None or ok(rs) is None or general(dj) != general(rs):
        return None
    want = expected(req, req["meta"]["fx"], req["meta"]["seed"], got[0], ctx, got[1])
    if want is None:
        return None
    code, added, removed = want
    fine = same_multiset(added, got[1]["added"]) and same_multiset(removed, got[1]["removed"]) \
        and all(d["path"].startswith("<rows:") for d in diffs)
    return code if fine else None


NOMINATED = {"w nominate": ("owner", "member"), "w nominate by co-admin": ("coadmin", "member2")}


def r_nominated(req, dj, rs, diffs, ctx):
    name, fx = short(req), req["meta"]["fx"]
    if name not in NOMINATED or ok(dj) is None or ok(rs) is None or general(dj) != general(rs):
        return None
    who, nominee = NOMINATED[name]
    fine = (req["meta"]["user"] == fx[who][0] and sent(req, "muid") == fx[nominee][1]
            and {d["path"] for d in diffs} == {"<discord>"} and discord(diffs, [fx[nominee][0]]))
    return "D-Q2: the nominee's Discord role sync" if fine else None


RULES = (("D-Q2", r_nominated), ("W4-COM-24", r_refused), ("W4-COM-10", r_rows), ("W4-COM-27", r_views),
         ("W4-COM-22", r_lists),
         ("W4-COM-6", r_lowercase))
