"""Wave 4b `mn:` write rules and the helpers both mentor rule modules use: the `mn` row deltas, the
notices Rust writes and who they reach, the Discord sync. See `rules_mentors` for what each rule checks."""

from __future__ import annotations

from ..core import sql
from .common import WHEN
from .mentors_apps import P
from .rules_answers import delta, django_failed, envelope_only, ok, rs_unchanged_dj_changed, says, unchanged

HELD = "l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL"  # platform::held_link!("l")
ACTIVE_USER = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"  # platform::active_user!()
NOT_SCOPED = "No active mentor scopes found for this user."
UPDATED = "Mentor status updated to {} successfully."
NOT_FOUND = "Mentor profile not found."
NOT_AUTH = {"GET": "You are not authorized to view this mentor's grants.",
            "PATCH": "You are not authorized to verify this mentor application.",
            "DELETE": "You are not authorized to revoke this mentor's grants."}
DQ2 = "Rust syncs Discord roles on every Mentor link change (D-Q2)"
SEE = "see the bug note"


def nm(req: dict) -> str:
    return req["name"][3:]


def fx(req: dict) -> dict:
    return req["meta"]["fx"]


def code(res: dict):
    return res["json"].get("statusCode") if isinstance(res["json"], dict) else None


def refused(res: dict, status_code: int, text: str) -> bool:
    return says(res, 400, text) and code(res) == status_code


def paths(diffs: list[dict]) -> set[str]:
    return {d["path"] for d in diffs}


def one(db: str, query: str, *args: str) -> str | None:
    rows = sql(db, query, *args)
    return rows[0][0] if rows else None


def name_of(ctx, uid: str) -> str | None:
    return one(ctx["args"].rs_db, "SELECT full_name FROM user WHERE id = %s", uid)


def ig_name(ctx, ig: str) -> str | None:
    return one(ctx["args"].rs_db, "SELECT name FROM interest_group WHERE id = %s", ig)


def users_of(f: dict) -> dict[str, str]:
    """muid -> id of the write users ([id, muid, college])."""
    return {v[1]: v[0] for v in f.values() if isinstance(v, list) and len(v) == 3 and "@" in str(v[1])}


def key(rows) -> list[tuple]:
    return sorted(map(tuple, rows))


def same_plus(diffs, rs_add=(), rs_drop=(), dj_add=(), dj_drop=()) -> bool:
    """Rust's `mn` change is Django's with `rs_add`/`rs_drop` more and `dj_add`/`dj_drop` (Django's own) less."""
    got = delta(diffs, "mn")
    if got is None:
        return not (rs_add or rs_drop or dj_add or dj_drop)
    dj, rs = got
    return (key(rs["added"] + list(dj_add)) == key(dj["added"] + list(rs_add))
            and key(rs["removed"] + list(dj_drop)) == key(dj["removed"] + list(rs_drop)))


def extras(diffs) -> list[tuple] | None:
    """Rust's added rows beyond Django's, when Rust also added all of Django's and removed the same; else None."""
    got = delta(diffs, "mn")
    if got is None:
        return []
    dj, rs = got
    left = key(rs["added"])
    if key(dj["removed"]) != key(rs["removed"]):
        return None
    for r in key(dj["added"]):
        if r not in left:
            return None
        left.remove(r)
    return left


def sal(actor: str, action: str, subject: str, entity: str = "mentor_application") -> tuple:
    return ("sal", actor, f"{action}|{subject}|{entity}|-")


def discord(diffs, users) -> bool:
    """Rust sent one `user-role update` per user of `users` and Django none (D-Q2)."""
    want = sorted(f"user-role<|=|>update<|=|>{u}" for u in set(users))
    got = next((d for d in diffs if d["path"] == "<discord>"), None)
    return (got is None and not want) or (got is not None and got["dj"] == [] and got["rs"] == want)


def admins(ctx, req, but: str | None = None) -> tuple[set, set]:
    """(must, may) Admins of a notice: the seed's held links and `boss` must get it; any Admin held now may, and the
    `mn` and `mx` setup Admins, whose links are gone at replay."""
    rows = sql(ctx["args"].rs_db, f"""SELECT DISTINCT u.id, l.created_at = '{WHEN}' FROM user_role_link l
                                     JOIN role r ON r.id = l.role_id JOIN user u ON u.id = l.user_id
                                     WHERE r.title = 'Admins' AND {HELD} AND {ACTIVE_USER}""")
    boss, areas = fx(req)["boss"][0], ctx.get("fx") or {}
    setup = {areas[a]["write"]["boss"][0] for a in ("mn", "mx") if "boss" in (areas.get(a) or {}).get("write", {})}
    return ({u for u, s in rows if s == "0"} | {boss}) - {but}, ({u for u, _ in rows} | {boss} | setup) - {but}


def leads(ctx, req, igs) -> list[tuple[str, set, set]]:
    """(group name, must, may) per group: `notes::ig_leads`, the area's `lead` for its group (`lead_off` holds an
    unverified link, so it is in neither set)."""
    f, out = fx(req), []
    for ig in igs:
        rows = sql(ctx["args"].rs_db, f"""SELECT u.id, l.created_at = '{WHEN}' FROM interest_group ig
                   JOIN role r ON r.title = CONCAT(ig.code, ' IGLead') JOIN user_role_link l ON l.role_id = r.id
                   JOIN user u ON u.id = l.user_id WHERE ig.id = %s AND {HELD} AND {ACTIVE_USER}""", ig)
        mine = {f["lead"][0]} if ig == f["ig"] else set()
        out.append((ig_name(ctx, ig), {u for u, s in rows if s == "0"} | mine, {u for u, _ in rows} | mine))
    return out


def sent(notes, want) -> bool:
    """Rust's extra notice rows are `want` [(title, text, by, must, may)]: once to each user of `must`, maybe to
    users of `may`, to no one else."""
    got: dict[str, list[str]] = {}
    for _, to, v in notes:
        got.setdefault(v, []).append(to)
    exp: dict[str, tuple[set, set]] = {}
    for title, text, by, must, may in want:
        k = f"{title}|{text[:80]}|{by}"
        m, n = exp.get(k, (set(), set()))
        exp[k] = (m | must, n | may)
    for k in got.keys() | exp.keys():
        to, (must, may) = got.get(k, []), exp.get(k, (set(), set()))
        if len(to) != len(set(to)) or not must <= set(to) <= may:
            return False
    return True


def r_long_linkedin(req, dj, rs, diffs, ctx):
    if django_failed(dj) and rs["status"] == 400 and code(rs) == 400 and len((req.get("body") or {}).get(
            "linkedin", "")) > 60 and rs["json"].get("message") == {
            "general": [], "linkedin": ["Ensure this field has no more than 60 characters."]} \
            and not any(p.startswith("<rows") for p in paths(diffs)) and unchanged(diffs, "mn"):
        return "the 60-character column is checked (Django: 500)"
    return None


def notices(req, ctx) -> tuple[list, list] | None:
    """(other rows, notices) Rust writes beyond Django for a write whose notice Django lost (W4-MEN-36)."""
    n, f, b = nm(req), fx(req), req.get("body") or {}
    who = {"w register ig": "a_ig", "w register company": "a_co", "w preferred-igs add": "m_ig",
           "w change-company company": "m_co"}.get(n)
    if who:
        me = f[who][0]
        name = name_of(ctx, me)
        owner = {f["owner"][0]}
        if n in ("w register company", "w change-company company"):
            text = f"{name} has applied to be a mentor for your company."
            return [sal(me, "MENTOR_APP_SUBMITTED", me)], [("New Mentor Application", text, me, owner, owner)]
        igs = b["preferred_ig_ids"]
        want = [("New IG Mentor Application", f"{name} has applied to be a mentor for {g}.", me, must, may)
                for g, must, may in leads(ctx, req, igs)]
        title, text = (("New IG Mentor Application", f"{name} has applied to be a ig mentor.") if n == "w register ig"
                       else ("IG Mentor Preference Change Request",
                             f"{name} has requested to change their Interest Groups."))
        return [], want + [(title, text, me, *admins(ctx, req))]
    boss = f["boss"][0]
    if n == "w deactivate":
        text = f"Your mentor account has been temporarily deactivated by an administrator. Reason: {b.get('reason')}"
        return [], [("Your Mentor Account has been Deactivated", text, boss, {f["d_on"][0]}, {f["d_on"][0]})]
    if n == "w reactivate":
        text = "Your mentor account has been reactivated. You can now resume your mentor activities."
        return [], [("Your Mentor Account has been Reactivated", text, boss, {f["m_off"][0]}, {f["m_off"][0]})]
    return None


def r_notices(req, dj, rs, diffs, ctx):
    both_ok = (dj["status"], rs["status"]) == (200, 200)
    want = notices(req, ctx) if both_ok and paths(diffs) == {"<rows:mn>"} else None
    more = extras(diffs) if want else None
    if more is None:
        return None
    if key(r for r in more if r[0] != "note") == key(want[0]) and sent([r for r in more if r[0] == "note"], want[1]):
        return "Rust cuts the notice to the columns and writes it (Django's write failed)"
    return None


def app_row(row: tuple, status: str, note_: str | None = None, by: str | None = None) -> tuple:
    """An `app` row with another status (and note or verifier)."""
    parts = row[2].split("|")
    parts[2] = status
    if note_ is not None:
        parts[3] = note_
    if by is not None:
        parts[5] = by
    return ("app", row[1], "|".join(parts))


def r_lead_approval(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w verify ig by lead" or not (says(dj, 200, UPDATED.format("APPROVED"))
                                                and says(rs, 200, UPDATED.format("APPROVED"))):
        return None
    got = delta(diffs, "mn")
    if got is None or got[0] != {"added": [], "removed": []} or paths(diffs) != {"<rows:mn>", "<discord>"}:
        return None
    lead, me, ig = f["lead"][0], f["p_ig"][0], f["ig"]
    old = key(got[1]["removed"])
    if len(old) != 1 or old[0][:2] != ("app", me) or old[0][2].split("|")[2] != "PENDING":
        return None
    text = f"{name_of(ctx, lead)} approved the IG mentor application for {name_of(ctx, me)}."
    rest = [r for r in key(got[1]["added"]) if r[0] != "note"]
    want = [app_row(old[0], "APPROVED", by=lead), ("grant", me, f"IG_MENTOR|IG_MENTOR|{ig}|1|{lead}|-"),
            ("role", me, "Mentor|1|1"), sal(lead, "MENTOR_VERIFY", me), ("uil", me, f"{ig}|MENTOR|1")]
    if rest == key(want) and discord(diffs, [me]) and sent(
            [r for r in got[1]["added"] if r[0] == "note"],
            [("IG Mentor Application Approved", text, lead, *admins(ctx, req))]):
        return f"Django's failed notice rolled its approval back; Rust approves; {DQ2}"
    return None


def r_resubmit(req, dj, rs, diffs, ctx):
    f, b = fx(req), req.get("body") or {}
    if nm(req) != "w register patch rejected" or not django_failed(dj) or not says(
            rs, 200, "Mentor registration updated and resubmitted successfully."):
        return None
    got, me, r = delta(diffs, "mn"), f["r_rej"][0], ok(rs)
    if got is None or got[0] != {"added": [], "removed": []} or (r["about"], r["linkedin"], r["status"]) != (
            b["about"], b["linkedin"], "PENDING"):
        return None
    old = {x[0]: x for x in map(tuple, got[1]["removed"])}
    if len(got[1]["removed"]) != 2 or set(old) != {"app", "um"} or old["app"][2].split("|")[2] != "REJECTED":
        return None
    um = old["um"][2].split("|")
    want = [app_row(old["app"], "PENDING", "-"), ("soc", me, b["linkedin"]),
            ("um", me, "|".join([b["about"]] + um[1:]))]
    if key(got[1]["added"]) == key(want):
        return "the rejected applicant resubmits (Django: 500 without a socials row)"
    return None


def r_reject_after_resubmit(req, dj, rs, diffs, ctx):
    b, n = req.get("body") or {}, nm(req)
    if n not in ("w reject no note", "w reject") or code(dj) != 400 or not (general_starts(
            dj, "This mentor application has already been rejected")):
        return None
    if n == "w reject no note":
        if rs["status"] == 400 and code(rs) == 400 and "verification_note" not in b and rs["json"]["message"] == {
                "general": [], "non_field_errors": ["Verification note is required when rejecting."]} \
                and not any(p.startswith("<rows") for p in paths(diffs)):
            return "Rust's application is PENDING after the resubmission, so the note is required"
        return None
    if rejects(req, rs, diffs, ctx):
        return "Rust rejects the resubmitted application (Django still held the old rejection)"
    return None


def rejects(req, rs, diffs, ctx) -> bool:
    """Rust rejected `r_rej`'s PENDING application and Django changed no row: the application, the audit row and
    the notice to every Admin but the actor (W4-MEN-36), nothing else."""
    f, b = fx(req), req.get("body") or {}
    got, boss, me = delta(diffs, "mn"), f["boss"][0], f["r_rej"][0]
    if not says(rs, 200, UPDATED.format("REJECTED")) or got is None or got[0] != {"added": [], "removed": []}:
        return False
    old = key(got[1]["removed"])
    if len(old) != 1 or old[0][:2] != ("app", me) or old[0][2].split("|")[2] != "PENDING":
        return False
    text = f"{name_of(ctx, boss)} has rejected the ig mentor application for {name_of(ctx, me)}."
    rest = [r for r in key(got[1]["added"]) if r[0] != "note"]
    return rest == key([app_row(old[0], "REJECTED", b["verification_note"]), sal(boss, "MENTOR_VERIFY", me)]) and sent(
        [r for r in got[1]["added"] if r[0] == "note"],
        [("IG Mentor Application Rejected", text, boss, *admins(ctx, req, boss))])


def general_starts(res: dict, text: str) -> bool:
    g = (res["json"].get("message") or {}).get("general") if isinstance(res["json"], dict) else None
    return bool(g) and len(g) == 1 and g[0].startswith(text)


def r_change_company(req, dj, rs, diffs, ctx):
    f, b = fx(req), req.get("body") or {}
    text = {"w change-company college org": "A valid company organization is required.",
            "w change-company ig tier": "Only company mentors can change their company affiliation."}.get(nm(req))
    if not text or not refused(rs, 400, text) or not rs_unchanged_dj_changed(diffs, "mn") or dj["status"] != 200:
        return None
    me = req["meta"]["user"]
    dj_change = delta(diffs, "mn")[0]
    apps = [r for r in dj_change["added"] if r[0] == "app"]
    ok_rows = all(r[0] in ("app", "sal") and r[1] == me for r in dj_change["added"]) and not dj_change["removed"]
    fits = (b.get("org_id") == f["orgs"]["col"]) if "college" in nm(req) else (me == f["m_off"][0])
    if ok_rows and len(apps) == 1 and apps[0][2].split("|")[1:3] == [b["org_id"], "PENDING"] and fits:
        return "change-company takes a company organisation and a company mentor only"
    return None


def r_unverified_lead(req, dj, rs, diffs, ctx):
    if nm(req) == "w verify ig by unverified lead" and req["meta"]["user"] == fx(req)["lead_off"][0] \
            and refused(rs, 403, NOT_AUTH["PATCH"]) and says(dj, 200, UPDATED.format("APPROVED")) \
            and envelope_only(diffs) and unchanged(diffs, "mn"):
        return SEE
    return None


def r_reapprove(req, dj, rs, diffs, ctx):
    if nm(req) == "w reapprove revoked" and req["path"] == f"{P}verify/{fx(req)['app']['m_co_co']}/" \
            and refused(rs, 400, "This mentor application has already been revoked.") \
            and says(dj, 200, UPDATED.format("APPROVED")) and rs_unchanged_dj_changed(diffs, "mn"):
        return SEE
    return None


def r_pending_scope(req, dj, rs, diffs, ctx):
    col = fx(req).get("orgs", {}).get("col")
    if nm(req) == "w persona pending scope" and (req.get("body") or {}).get("scope_id") == col \
            and refused(rs, 403, "You do not hold an active mentor grant for the requested scope.") \
            and (ok(dj) or {}).get("active_scope_id") == col and rs_unchanged_dj_changed(diffs, "mn") \
            and [r[2] for r in delta(diffs, "mn")[0]["added"]] == [f"mentor|CAMPUS_MENTOR|{col}|-"]:
        return "the campus grant sits on a pending application, which holds no scope"
    return None


def r_persona_switch(req, dj, rs, diffs, ctx):
    n, me = nm(req), req["meta"]["user"]
    if n not in ("w persona company", "w persona reactivated", "w persona learner") or paths(diffs) != {
            "<rows:mn>"} or (dj["status"], rs["status"]) != (200, 200):
        return None
    dj_c, rs_c = delta(diffs, "mn")
    if len(dj_c["added"]) != 1 or len(dj_c["removed"]) != 1 or len(rs_c["removed"]) != 1:
        return None
    new, was, rs_was = dj_c["added"][0], dj_c["removed"][0][2], rs_c["removed"][0][2]
    want = [("set", me, new[2].rsplit("|", 1)[0] + "|switched"), sal(me, "PERSONA_SWITCH", me, "user_settings")]
    col = f"mentor|CAMPUS_MENTOR|{fx(req)['orgs']['col']}|-"
    prior = was.rsplit("|", 1)[0] == rs_was.rsplit("|", 1)[0] or (n == "w persona company" and was == col)
    if new[:2] == ["set", me] and key(rs_c["added"]) == key(want) and rs_c["removed"][0][:2] == ["set", me] and prior:
        return "the switch is stamped and logged (PERSONA_SWITCH)"
    return None


def r_revoke(req, dj, rs, diffs, ctx):
    n, f, me = nm(req), fx(req), req["meta"]["user"]
    if n not in ("w revoke", "w revoke by admin", "w unassign ig", "w unassign") or (dj["status"], rs["status"]) != (
            200, 200) or not paths(diffs) <= {"<rows:mn>", "<discord>"}:
        return None
    got = delta(diffs, "mn")
    if got is None:
        return None
    revoked = [r for r in got[0]["added"] if r[0] == "app" and r[2].split("|")[2] == "GRANT_REVOKED"]
    add, drop = [sal(me, "MENTOR_REVOKE", r[1]) for r in revoked], []
    if n == "w revoke":
        m_co = f["m_co"][0]
        add.append(("set", m_co, "learner|-|-|switched"))
        drop.append(("set", m_co, f"mentor|COMPANY_MENTOR|{f['orgs']['co1']}|switched"))
    if revoked and same_plus(diffs, rs_add=add, rs_drop=drop) and discord(diffs, [r[1] for r in revoked]):
        return f"MENTOR_REVOKE per revoked application{'; W4-MEN-26' if drop else ''}; {DQ2}"
    return None


def assigned(req, dj, rs, diffs) -> bool:
    """An admin assignment both servers made, Rust also syncing each named user's Discord roles (D-Q2)."""
    ids = users_of(fx(req))
    users = [ids.get(m) for m in (req.get("body") or {}).get("user_muids", [])]
    return nm(req).startswith("w assign ") and (dj["status"], rs["status"]) == (200, 200) and paths(diffs) <= {
        "<rows:mn>", "<discord>"} and None not in users and discord(diffs, users)


def r_assign_campus(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) == "w assign campus" and assigned(req, dj, rs, diffs) and same_plus(
            diffs, dj_add=[("uol", f["as3"][0], f"{f['orgs']['col']}|1")]):
        return f"{SEE}; {DQ2}"
    return None


def r_verify_sync(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) == "w verify company" and req["meta"]["user"] == f["owner"][0] and req["path"] == f"{P}verify/" \
            f"{f['app']['p_co']}/" and says(dj, 200, UPDATED.format("APPROVED")) and says(
            rs, 200, UPDATED.format("APPROVED")) and paths(diffs) == {"<discord>"} and discord(diffs, [f["p_co"][0]]):
        return f"the owner's approval made the same rows; {DQ2}"
    return None


def r_assign(req, dj, rs, diffs, ctx):
    if nm(req) != "w assign campus" and assigned(req, dj, rs, diffs) and delta(diffs, "mn") is None:
        return DQ2
    return None


WRITE_RULES = (("W4-MEN-33", r_long_linkedin), ("W4-MEN-36", r_notices), ("W4-MEN-36-D-Q2", r_lead_approval),
               ("W4-MEN-22", r_resubmit), ("W4-MEN-22", r_reject_after_resubmit), ("W4-MEN-12", r_change_company),
               ("W4-MEN-3", r_unverified_lead), ("W4-MEN-2", r_reapprove), ("W4-MEN-9", r_pending_scope),
               ("W4-MEN-26", r_persona_switch), ("W4-MEN-4-D-Q2", r_revoke), ("W4-MEN-8-D-Q2", r_assign_campus),
               ("D-Q2", r_assign), ("D-Q2", r_verify_sync))
