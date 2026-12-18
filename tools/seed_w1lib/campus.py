"""Campus: college rows, campus IG chapters, campus social links and learning circles."""

from __future__ import annotations

from .constants import TOPICS
from .context import Context


def colleges(ctx: Context) -> None:
    """A college row for nine in ten College organizations, some verified, some with a lead."""
    g = ctx.g
    rows = []
    for n, org in enumerate(ctx.colleges):
        if n % 10 == 9:
            continue  # a College organization without a college row
        members = ctx.college_members[org]
        rows.append((g.uid(), n % 5, org, g.chance(0.7), *ctx.audit,
                     g.rng.choice(members) if members and g.chance(0.6) else None))
    g.insert("college", ["id", "level", "org_id", "verified", "updated_by", "updated_at", "created_by", "created_at",
                         "lead_id"], rows)


def chapters(ctx: Context, holders: dict[str, list[dict]]) -> list[tuple]:
    """A chapter per CampusIGLead holder's college and group (a second lead of the same chapter
    becomes its co-lead), then two random groups for each of the first 15 colleges. Returns the
    rows, in insert order; column 5 is is_active."""
    g = ctx.g
    found: dict[tuple[str, str], list] = {}
    for title in ("AI CampusIGLead", "WEB CampusIGLead"):
        code = title.split()[0]
        for u in holders[title]:
            key = (ctx.only_college(u), ctx.ig[code])
            if key in found:
                found[key][11] = u["id"]  # second lead of the same chapter becomes its co-lead
            else:
                found[key] = [g.uid(), *key, u["id"], f"{code} chapter", True, *ctx.created_audit, None, None]
    for org in ctx.colleges[:15]:
        for ig_id, _, _ in g.rng.sample(ctx.igs, 2):
            if (org, ig_id) not in found:
                members = ctx.college_members[org]
                found[(org, ig_id)] = [g.uid(), org, ig_id, g.rng.choice(members) if members else None,
                                       None, g.chance(0.85), *ctx.created_audit,
                                       "https://icons.example.test/chapter.png" if g.chance(0.3) else None, None]
    rows = [tuple(c) for c in found.values()]
    g.insert("campus_ig_chapter", ["id", "org_id", "ig_id", "lead_id", "description", "is_active", "created_by",
                                   "created_at", "updated_by", "updated_at", "icon_link", "co_lead_id"], rows)
    return rows


def social_links(ctx: Context) -> None:
    """One to four social links for each of the first 12 colleges."""
    g = ctx.g
    social = []
    for n, org in enumerate(ctx.colleges[:12]):
        for platform in g.rng.sample(["linkedin", "instagram", "twitter", "youtube", "website", "facebook"],
                                     1 + n % 4):
            social.append((g.uid(), org, platform, f"https://{platform}.example.test/campus-{n}",
                           *ctx.created_audit))
    g.insert("campus_social_link", ["id", "org_id", "platform", "url", "created_by", "created_at", "updated_by",
                                    "updated_at"], social)


def learning_circles(ctx: Context) -> None:
    """Learning circles, mostly at a college, each with a lead and invited, accepted or pending
    members (from the college when it has two or more)."""
    g, now, active_ids = ctx.g, ctx.now, ctx.active_ids
    circles, members_rows = [], []
    for n in range(max(40, ctx.n_users // 40)):
        org = g.rng.choice(ctx.colleges) if g.chance(0.9) else None
        cid = g.uid()
        circles.append((cid, f"Circle {n}: {g.rng.choice(TOPICS)}"[:100], "We meet weekly.", f"circle-{n}",
                        f"W1LC{n:05d}", g.rng.choice(ctx.all_igs)[0], org, now, g.rng.choice(active_ids),
                        g.at(-400, -1), g.rng.randint(0, 60) * 50, n + 1))
        candidates = ctx.college_members[org] if org and len(ctx.college_members[org]) >= 2 else active_ids
        for k, uid_ in enumerate(g.rng.sample(candidates, min(len(candidates), g.rng.randint(2, 8)))):
            invited = k > 0 and g.chance(0.15)
            accepted = None if invited and g.chance(0.5) else (not invited or g.chance(0.5))
            members_rows.append((g.uid(), uid_, cid, k == 0, invited, accepted, now if accepted else None,
                                 g.at(-300, -1), None, "LEAD" if k == 0 else ("MENTOR" if k == 1 and g.chance(0.2)
                                                                              else "LEARNER"),
                                 g.chance(0.95) or k == 0, None, None))
    g.insert("learning_circle", ["id", "title", "description", "name", "circle_code", "ig_id", "org_id", "updated_at",
                                 "created_by", "created_at", "cached_total_karma", "cached_rank"], circles)
    g.insert("user_circle_link", ["id", "user_id", "circle_id", "lead", "is_invited", "accepted", "accepted_at",
                                  "created_at", "invited_by", "assignment_type", "is_active", "assigned_by",
                                  "unassigned_at"], members_rows)
