"""Interest groups: the rich new group (NEW_IG) with its members, IG images, community partners,
impact projects and media content."""

from __future__ import annotations

import datetime as dt
import json
import sys

from .constants import NEW_IG, TOPICS
from .context import Context
from .generator import SYSTEM_ID


def rich_interest_group(ctx: Context, holders: dict[str, list[dict]]) -> None:
    """NEW_IG's row with every optional field (leads, thinktank, sponsor), its three mentor links
    (approved, without an application, inactive) and a sample of learners."""
    g, now, hw_id = ctx.g, ctx.now, ctx.hw_id
    lead_muids = [{"muid": u["muid"]} for u in holders["IG Lead"][:2]] + [{"muid": "ghost-lead@mulearn"}]
    think_muids = [{"muid": u["muid"]} for u in holders["Associate"][:2]]
    g.insert("interest_group", ["id", "name", "code", "icon", "category", "updated_by", "updated_at", "created_by",
                                "created_at", "about", "prerequisites", "resource", "career_opportunities",
                                "top_blogs", "people_to_follow", "leads", "mentors", "thinktank", "office_hours",
                                "status", "sponsor_company_id", "sponsor_status"],
             [(hw_id, NEW_IG[0], NEW_IG[1], None, NEW_IG[2], *ctx.audit,
               "Soldering, microcontrollers and the occasional magic smoke.",
               json.dumps(["Basic electronics", "Curiosity"]), "https://hw.example.test/start",
               json.dumps(["Embedded engineer", "Robotics"]), json.dumps(["https://blog.example.test/hw"]),
               json.dumps(["@makers"]), json.dumps(lead_muids), json.dumps([{"muid": "legacy-mentor@mulearn"}]),
               json.dumps(think_muids), "Saturdays 19:00 IST", "active", ctx.verified_companies[0]["id"],
               "approved")])

    if len(ctx.approved_mentors) < 2:
        sys.exit("seed_w1: seed.py made fewer than 2 approved mentors; use more --users")
    hw_mentor_no_app = ctx.take()                # mentor link, no application at all
    hw_mentors = [ctx.approved_mentors[0], hw_mentor_no_app["id"], ctx.approved_mentors[1]]
    uil_rows = [(g.uid(), hw_mentors[0], hw_id, SYSTEM_ID, now, "MENTOR", True),  # approved application
                (g.uid(), hw_mentors[1], hw_id, SYSTEM_ID, now, "MENTOR", True),
                (g.uid(), hw_mentors[2], hw_id, SYSTEM_ID, now, "MENTOR", False)]  # inactive link
    learners = [u for u in ctx.active_ids if u not in hw_mentors]
    for uid_ in g.rng.sample(learners, min(len(learners), max(10, ctx.n_users // 60))):
        uil_rows.append((g.uid(), uid_, hw_id, SYSTEM_ID, g.at(-300, -1), "LEARNER", g.chance(0.9)))
    g.insert("user_ig_link", ["id", "user_id", "ig_id", "created_by", "created_at", "assignment_type", "is_active"],
             uil_rows)


def images(ctx: Context) -> None:
    """Cover and icon media for most groups (DS's cover is READY, never ATTACHED), plus one
    PENDING and one FAILED asset attached to nothing."""
    g, now, admin = ctx.g, ctx.now, ctx.admin
    assets, attachments = [], []

    def asset(purpose: str, folder: str, status: str) -> str:
        mid = g.token("med_")
        assets.append((mid, g.token("upl_"), admin, purpose, f"interest_group/{folder}/{g.uid()}.webp", status,
                       "PUBLIC", "image/webp", g.rng.randint(20_000, 900_000), 1440 if folder == "cover" else 512,
                       1024 if folder == "cover" else 512, f'"{g.rng.getrandbits(128):032x}"', None, admin, admin,
                       now, now))
        return mid

    for n, (ig_id, _, code) in enumerate(ctx.all_igs):
        if code == "DS":  # cover attached but never finished: hidden by the ATTACHED filter
            attachments.append((asset("ig_cover", "cover", "READY"), "interest_group", ig_id, "cover", 0, now))
            continue
        if n % 3 != 2:
            attachments.append((asset("ig_cover", "cover", "ATTACHED"), "interest_group", ig_id, "cover", 0, now))
        if n % 2 == 0:
            attachments.append((asset("ig_icon", "icon", "ATTACHED"), "interest_group", ig_id, "icon", 0, now))
    asset("ig_cover", "cover", "PENDING")
    asset("ig_icon", "icon", "FAILED")
    g.insert("media_asset", ["id", "upload_id", "owner_id", "purpose", "storage_key", "status", "visibility",
                             "mime_type", "size_bytes", "width", "height", "etag", "expires_at", "created_by",
                             "updated_by", "created_at", "updated_at"], assets)
    g.insert("media_attachment", ["id", "media_id", "target_type", "target_id", "role", "sort_order", "created_at"],
             [(i + 1, *a) for i, a in enumerate(attachments)])


def partners(ctx: Context) -> None:
    """Eight community partners with a varying set of optional fields, linked to groups by code;
    the last one has no group."""
    g, now = ctx.g, ctx.now
    rows = []
    for i, name in enumerate(["Kochi Makers", "Open Source Kerala", "Café Coders", "Women Who Build",
                              "Data Circle", "Cloud Native Kochi", "Game Devs of Malabar", "Partner Without IG"]):
        rows.append((g.uid(), name, f"community-partner/{i}.png" if i % 3 else None,
                     f"{name}: a community partner." if i % 4 else None,
                     f"https://linkedin.example.test/{i}", f"https://github.example.test/{i}" if i % 2 else None,
                     f"https://partner{i}.example.test", None if i % 3 == 0 else f"https://ig.example.test/{i}",
                     *ctx.created_audit))
    g.insert("community_partner", ["id", "name", "logo_key", "description", "linkedin", "github", "website",
                                   "instagram", "created_by", "created_at", "updated_by", "updated_at"], rows)
    partner_igs = [["AI", "WEB"], ["WEB", "CLOUD"], ["AI"], ["HW"], ["DS"], ["CLOUD"], ["GAME"], []]
    g.insert("ig_community_partner_link", ["id", "community_partner_id", "ig_id", "created_by", "created_at"],
             [(g.uid(), p[0], ctx.ig[code], SYSTEM_ID, now) for p, codes in zip(rows, partner_igs) for code in codes])


def impact_projects(ctx: Context) -> None:
    """Impact projects for AI (3), HW (2), WEB and CLOUD (1 each)."""
    g = ctx.g
    projects = []
    for ig_id, name, code in ctx.all_igs:
        for k in range({"AI": 3, "HW": 2, "WEB": 1, "CLOUD": 1}.get(code, 0)):
            projects.append((g.uid(), ig_id, f"{name} impact project {k + 1}", f"What {name} built, part {k + 1}.",
                             *ctx.audit))
    g.insert("impact_project", ["id", "ig_id", "title", "description", "updated_by", "updated_at", "created_by",
                                "created_at"], projects)


def media_content(ctx: Context) -> None:
    """Sixteen media items of every content type, past and upcoming, linked to 0-2 groups; one
    upcoming item is deleted."""
    g, now, today, ig = ctx.g, ctx.now, ctx.today, ctx.ig
    media, media_links = [], []
    kinds = ["office_hours", "salt_mango_tree", "inspiration_station", "grab_your_superpowers"]
    for i, offset in enumerate([-30, -7, -1, 0, 0, 1, 3, 7, 14, 30, 45, 60, -60, 2, 10, 21]):
        mid = g.uid()
        linked = [ig[c] for c in (["AI", "WEB"], ["HW"], ["CLOUD"], [], ["AI"])[i % 5]]
        media.append((mid, kinds[i % 4], f"W1 media {i}: {g.rng.choice(TOPICS)}", today + dt.timedelta(days=offset),
                      dt.time(18 + i % 3, 0, 0) if i % 4 else None, "A session." if i % 2 else None,
                      f"https://meet.example.test/media-{i}" if i % 5 else None, f"Speaker {i}",
                      "Engineer" if i % 2 else None, json.dumps(linked) if linked else None,
                      f"media/poster/{i}.webp" if i % 3 else None, "College of Engineering 1" if i % 4 == 1 else None,
                      ["NORTH", "CENTRAL", "SOUTH", None][i % 4], SYSTEM_ID, SYSTEM_ID, now, now,
                      now - dt.timedelta(days=1) if i == 6 else None))  # one deleted upcoming item
        media_links += [(g.uid(), mid, ig_id, now) for ig_id in linked]
    g.insert("media_content", ["id", "content_type", "title", "date", "time", "description", "link", "performer",
                               "designation", "interest_groups", "poster_thumbnail", "campus", "zone", "created_by",
                               "updated_by", "created_at", "updated_at", "deleted_at"], media)
    g.insert("ig_media_content_link", ["id", "media_content_id", "ig_id", "created_at"], media_links)
