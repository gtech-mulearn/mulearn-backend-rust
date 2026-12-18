#!/usr/bin/env python3
"""Wave 1 layer of the synthetic dataset: load it after tools/seed.py, on the same database.

seed.py writes the base (users, orgs, interest groups, karma, mentors). This adds what the wave 1
public reads need: events in every scope, status and time window, with categories, collaborators,
interests and linked tasks; interest-group images, community partners, impact projects and media
content; jobs with rules and hiring posts; college rows, learning circles, campus social links and
campus IG chapters; the app version settings; coupon codes; mentorship sessions in every status
with participants; and the role holders the permission checks need.

It re-runs seed.py's build in process with the same --seed, --users and --today to learn the base
ids, so it never reads the database, and the same arguments give byte-identical SQL. Its random
stream is separate from seed.py's, so seed.py's own output does not change.

Tables seed.py owns only get rows added. The tables in TABLES are emptied and rewritten: on the
dev clone their rows point at dev users and events that seed.py removed. system_setting loses only
its app_* keys.

Fixed handles for tests (the ids change with --seed, these do not):
    coupon codes        COUPONS below (user_coupon_link.coupon)
    role holders        role titles in LEAD_ROLES, verified and active links
    duplicate links     the user with two user_organization_link rows to org code DUP_COLLEGE_CODE
    mentor by grant     user_mentor/mentor_application/mentor_scope_grant for a user with no
                        Mentor role (application reason GRANT_ONLY_REASON)
    showcase events     events.slug 'w1-*' (SHOWCASE)
    showcase sessions   mentorship_session.title 'W1 showcase *'
    TOP100 board        task_list.event 'TOP100' (two tasks, one with hashtag TOP100_PROPOSAL)

Usage:
    python3 tools/seed.py    --seed 1 --users 3000 --today 2026-12-18 | mysql mu_test_w1
    python3 tools/seed_w1.py --seed 1 --users 3000 --today 2026-12-18 | mysql mu_test_w1
"""

from __future__ import annotations

import argparse
import datetime as dt
import importlib.util
import json
import random
import sys
import uuid
from collections import defaultdict
from pathlib import Path

_spec = importlib.util.spec_from_file_location("seed", Path(__file__).resolve().parent / "seed.py")
seed = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(seed)
SYSTEM_ID, sql = seed.SYSTEM_ID, seed.sql

B62 = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
COUPONS = [("W1-FREE-100", "ticket"), ("W1-STUDENT", "ticket")]  # user_coupon_link.coupon is varchar(15)
DUP_COLLEGE_CODE = "CE0003"
GRANT_ONLY_REASON = "w1: grant without the Mentor role"
NEW_IG = ("Hardware Hacking", "HW", "maker")  # the one IG with leads, thinktank and a sponsor
# Never "BC IGLead": role titles are unique case-insensitively, and a test creates "bc IGLead".
LEAD_ROLES = [("Associate", 3), ("IG Lead", 3), ("AI IGLead", 3), ("WEB IGLead", 2), ("CLOUD IGLead", 2),
              ("AI CampusIGLead", 2), ("WEB CampusIGLead", 2)]
APP_SETTINGS = [("app_android_min_version", "1.2.0"), ("app_android_latest_version", "1.3.3"),
                ("app_android_store_url", "https://play.google.com/store/apps/details?id=org.mulearn.app"),
                ("app_ios_min_version", ""), ("app_ios_latest_version", "1.3.3")]  # no app_ios_store_url row
STATUSES = ["draft", "pending_campus_approval", "pending_approval", "pending_mentor_approval", "published",
            "ongoing", "completed", "cancelled", "rejected"]
EVENT_TYPES = ["hackathon", "workshop", "webinar", "seminar", "bootcamp", "meetup", "conference", "competition",
               "ideathon", "cultural_event", "sports_event", "community_event", "expo", "networking_event",
               "tech_talk", "others"]
TOPICS = ["Open Source Sprint", "Builder's Night", "Café Code", "GenAI Jam", "Rust for Beginners", "Design Crit",
          "Cloud Clinic", "Résumé Review", "CTF Warm-up", "IoT Garage", "Product Teardown", "Data Storytelling"]
TAGS = ["ai", "open-source", "git", "web", "mobile", "iot", "design", "career", "cloud", "security", "data",
        "community"]
CITIES = ["Kochi", "Thiruvananthapuram", "Kozhikode", "Thrissur", "Bengaluru", "Chennai"]
JOB_STATUSES = ["Active", "Draft", "Closed", "Expired", "Pending Approval", "Needs Revision", "Rejected"]
SESSION_STATUSES = ["REQUESTED", "PENDING_APPROVAL", "SCHEDULED", "COMPLETED", "CANCELLED", "REJECTED"]
SESSION_TYPE = {"IG_MENTOR": "ig_session", "CAMPUS_MENTOR": "campus_session", "COMPANY_MENTOR": "company_session"}

# Emptied, then rewritten (or left empty: their dev rows point at rows seed.py removed).
TOP100_PROPOSAL = "#thc-realworld-problem-proposal"  # the hashtag top100/leaderboard requires
SHOWCASE = ["w1-upcoming-featured", "w1-ongoing", "w1-published-ongoing", "w1-published-past", "w1-completed",
            "w1-campus", "w1-ig", "w1-campus-ig", "w1-company", "w1-draft", "w1-pending-campus-approval",
            "w1-pending-approval", "w1-pending-mentor-approval", "w1-cancelled", "w1-rejected", "w1-deleted",
            "w1-min-karma-zero", "w1-maker-cluster", "w1-partner"]

TABLES = ["events_connection", "events_interest", "events_log", "event_tag_link", "company_collaboration",
          "categories", "media_attachment", "media_asset", "user_job_application", "company_job_applications",
          "company_job_rules", "company_jobs", "hiring", "college", "user_circle_link", "circle_meeting_log",
          "learning_circle", "ig_community_partner_link", "community_partner", "campus_social_link",
          "campus_ig_chapter", "impact_project_link", "impact_project_user_link", "impact_project",
          "ig_media_content_link", "media_content", "user_coupon_link"]
# seed.py's tables this adds rows to (never deletes or updates).
ADDED = ["role", "user_role_link", "interest_group", "user_ig_link", "user_organization_link", "user_mentor",
         "mentor_application", "mentor_scope_grant", "mentorship_session", "mentorship_session_user_link",
         "events", "task_list", "karma_activity_log"]


class Base(seed.Gen):
    """seed.py's generator, recording rows instead of writing SQL. Row values are built before
    insert() is called, so the random stream, and so every id, is exactly seed.py's."""

    def __init__(self, s: int, today: dt.date):
        super().__init__(s, today)
        self.rows: dict[str, list[dict]] = {}

    def insert(self, table: str, cols: list[str], rows: list[tuple]) -> None:
        self.rows.setdefault(table, []).extend(dict(zip(cols, r)) for r in rows)


class Gen:
    def __init__(self, s: int, now: dt.datetime):
        self.rng = random.Random(f"seed_w1:{s}")
        self.now = now
        self.out: list[str] = []

    def uid(self) -> str:
        return str(uuid.UUID(int=self.rng.getrandbits(128), version=4))

    def token(self, prefix: str) -> str:
        return prefix + "".join(self.rng.choice(B62) for _ in range(22))

    def chance(self, p: float) -> bool:
        return self.rng.random() < p

    def weighted(self, pairs: list[tuple]):
        return self.rng.choices([v for v, _ in pairs], weights=[w for _, w in pairs])[0]

    def at(self, lo_days: float, hi_days: float) -> dt.datetime:
        """A time between now+lo and now+hi days, on a quarter hour."""
        q = self.rng.randint(int(lo_days * 96), int(hi_days * 96))
        return self.now + dt.timedelta(minutes=15 * q)

    def insert(self, table: str, cols: list[str], rows: list[tuple]) -> None:
        for r in rows:
            assert len(r) == len(cols), (table, r)
        seed.Gen.insert(self, table, cols, rows)


def build(g: Gen, base: Base, n_users: int) -> None:  # noqa: C901 - one linear script, section by section
    R = base.rows
    now = g.now
    audit = (SYSTEM_ID, now, SYSTEM_ID, now)  # updated_by, updated_at, created_by, created_at
    today = now.date()

    # ---------------------------------------------------------------- what seed.py made
    users = R["user"]
    role_title = {r["id"]: r["title"] for r in R["role"]}
    titles: dict[str, list[str]] = defaultdict(list)
    for link in R["user_role_link"]:
        titles[link["user_id"]].append(role_title[link["role_id"]])
    igs = [(i["id"], i["name"], i["code"]) for i in R["interest_group"]]
    ig = {code: i for i, _, code in igs}
    orgs = R["organization"]
    org_type = {o["id"]: o["org_type"] for o in orgs}
    org_by_code = {o["code"]: o["id"] for o in orgs}
    colleges = [o["id"] for o in orgs if o["org_type"] == "College"]
    communities = [o["id"] for o in orgs if o["org_type"] == "Community"]
    companies = R["company"]  # 5 verified, 1 pending
    verified_companies = [c for c in companies if c["status"] == "verified"]
    links: dict[str, list[dict]] = defaultdict(list)
    college_members: dict[str, list[str]] = defaultdict(list)
    for link in R["user_organization_link"]:
        links[link["user_id"]].append(link)
        if org_type[link["org_id"]] == "College":
            college_members[link["org_id"]].append(link["user_id"])
    active = [u for u in users[1:] if u["suspended_at"] is None]
    active_ids = [u["id"] for u in active]
    admin = users[1]["id"]  # seed.py gives people[0] the Admins role
    students = [u for u in active if "Student" in titles[u["id"]]]
    event_type_id = next(t["id"] for t in R["task_type"] if t["title"] == "Event")
    mentor_um = {m["user_id"]: m for m in R["user_mentor"]}
    approved_mentors = [a["user_id"] for a in R["mentor_application"]
                        if a["status"] == "APPROVED" and mentor_um[a["user_id"]]["is_active"]]
    grants = [gr for gr in R["mentor_scope_grant"] if gr["is_active"]]

    # Fixed fixtures come from the highest user ids with only the Student role: tests pick users
    # by ascending id at small offsets, so these rarely become someone else's fixture.
    pool = sorted((u for u in active[1:] if titles[u["id"]] == ["Student"]), key=lambda u: u["id"], reverse=True)
    used: list[str] = []
    used_set: set[str] = set()

    def take(pred=lambda u: True) -> dict:
        for u in pool:
            if u["id"] not in used_set and pred(u):
                used.append(u["id"])
                used_set.add(u["id"])
                return u
        sys.exit("seed_w1: too few users for the fixed fixtures; use --users 300 or more")

    def only_college(u) -> str | None:
        ls = links[u["id"]]
        return ls[0]["org_id"] if len(ls) == 1 and org_type[ls[0]["org_id"]] == "College" and ls[0]["verified"] \
            else None

    # ---------------------------------------------------------------- roles and their holders
    hw_id = g.uid()
    new_roles = {title: g.uid() for title, _ in LEAD_ROLES}
    new_roles[NEW_IG[0]] = g.uid()
    g.insert("role", ["id", "title", "description", "updated_by", "updated_at", "created_by", "created_at",
                      "is_execom_role"],
             [(rid, t, f"{t} Interest Group Member" if t == NEW_IG[0] else None, *audit, False)
              for t, rid in new_roles.items()])

    rl_rows = []

    def give(u: dict, title: str, verified: bool = True, is_active: bool = True) -> None:
        rl_rows.append((g.uid(), u["id"], new_roles[title], verified, SYSTEM_ID, now, None, is_active, False))

    holders: dict[str, list[dict]] = {}
    for title, k in LEAD_ROLES:
        holders[title] = [take(only_college if "CampusIGLead" in title else (lambda u: True)) for _ in range(k)]
        for u in holders[title]:
            give(u, title)
    give(holders["AI IGLead"][2], "CLOUD IGLead")      # one person leading two groups
    give(take(), "IG Lead", verified=False)            # unverified link: grants nothing
    give(take(), "AI IGLead", is_active=False)         # inactive link: grants nothing
    g.insert("user_role_link", ["id", "user_id", "role_id", "verified", "created_by", "created_at", "ig_id",
                                "is_active", "is_primary"], rl_rows)

    # ---------------------------------------------------------------- a mentor by grant only
    # The dashboard calendar treats an approved, active grant as "mentor" without the Mentor role.
    grant_only = take()
    um_id, app_id = g.uid(), g.uid()
    g.insert("user_mentor", ["id", "user_id", "updated_by", "updated_at", "created_by", "created_at", "mentor_tier",
                             "status", "is_active"],
             [(um_id, grant_only["id"], *audit, "IG_MENTOR", "verified", True)])
    g.insert("mentor_application", ["id", "user_id", "mentor_tier", "status", "reason", "created_by_id",
                                    "updated_by_id", "created_at", "updated_at"],
             [(app_id, grant_only["id"], "IG_MENTOR", "APPROVED", GRANT_ONLY_REASON, SYSTEM_ID, SYSTEM_ID, now,
               now)])
    g.insert("mentor_scope_grant", ["id", "mentor_id", "scope_type", "scope_id", "is_active", "granted_by",
                                    "granted_at", "application_id"],
             [(g.uid(), um_id, "IG_MENTOR", ig["AI"], True, admin, now, app_id)])

    # ---------------------------------------------------------------- organization links
    uol_cols = ["id", "user_id", "org_id", "department_id", "graduation_year", "verified", "is_alumni",
                "created_by", "created_at"]
    dup_user = take(lambda u: not links[u["id"]])
    dup_org = org_by_code[DUP_COLLEGE_CODE]
    uol_rows = [(g.uid(), dup_user["id"], dup_org, None, "2027", True, False, SYSTEM_ID, now - dt.timedelta(days=40)),
                (g.uid(), dup_user["id"], dup_org, None, "2027", False, False, SYSTEM_ID, now - dt.timedelta(days=2))]
    with_college = [u for u in students if u["id"] not in used_set
                    and any(org_type[l["org_id"]] == "College" for l in links[u["id"]])]
    for u in g.rng.sample(with_college, min(len(with_college), max(5, n_users // 300))):
        own = [l["org_id"] for l in links[u["id"]]]
        other = g.rng.choice([c for c in colleges if c not in own])
        uol_rows.append((g.uid(), u["id"], other, None, str(g.rng.randint(2015, 2023)), True, True, SYSTEM_ID,
                         g.at(-700, -30)))
    g.insert("user_organization_link", uol_cols, uol_rows)

    # ---------------------------------------------------------------- coupons and app settings
    coupon_users = [take() for _ in COUPONS]
    g.insert("user_coupon_link", ["id", "user_id", "coupon", "type", "created_by", "created_at"],
             [(g.uid(), u["id"], code, kind, SYSTEM_ID, now) for u, (code, kind) in zip(coupon_users, COUPONS)])
    g.insert("system_setting", ["key", "value", "updated_at", "created_at"],
             [(k, v, now, now) for k, v in APP_SETTINGS])

    # ---------------------------------------------------------------- the rich interest group
    lead_muids = [{"muid": u["muid"]} for u in holders["IG Lead"][:2]] + [{"muid": "ghost-lead@mulearn"}]
    think_muids = [{"muid": u["muid"]} for u in holders["Associate"][:2]]
    g.insert("interest_group", ["id", "name", "code", "icon", "category", "updated_by", "updated_at", "created_by",
                                "created_at", "about", "prerequisites", "resource", "career_opportunities",
                                "top_blogs", "people_to_follow", "leads", "mentors", "thinktank", "office_hours",
                                "status", "sponsor_company_id", "sponsor_status"],
             [(hw_id, NEW_IG[0], NEW_IG[1], None, NEW_IG[2], *audit,
               "Soldering, microcontrollers and the occasional magic smoke.",
               json.dumps(["Basic electronics", "Curiosity"]), "https://hw.example.test/start",
               json.dumps(["Embedded engineer", "Robotics"]), json.dumps(["https://blog.example.test/hw"]),
               json.dumps(["@makers"]), json.dumps(lead_muids), json.dumps([{"muid": "legacy-mentor@mulearn"}]),
               json.dumps(think_muids), "Saturdays 19:00 IST", "active", verified_companies[0]["id"], "approved")])
    all_igs = igs + [(hw_id, NEW_IG[0], NEW_IG[1])]

    if len(approved_mentors) < 2:
        sys.exit("seed_w1: seed.py made fewer than 2 approved mentors; use more --users")
    hw_mentor_no_app = take()                # mentor link, no application at all
    hw_mentors = [approved_mentors[0], hw_mentor_no_app["id"], approved_mentors[1]]
    uil_rows = [(g.uid(), hw_mentors[0], hw_id, SYSTEM_ID, now, "MENTOR", True),  # approved application
                (g.uid(), hw_mentors[1], hw_id, SYSTEM_ID, now, "MENTOR", True),
                (g.uid(), hw_mentors[2], hw_id, SYSTEM_ID, now, "MENTOR", False)]  # inactive link
    learners = [u for u in active_ids if u not in hw_mentors]
    for uid_ in g.rng.sample(learners, min(len(learners), max(10, n_users // 60))):
        uil_rows.append((g.uid(), uid_, hw_id, SYSTEM_ID, g.at(-300, -1), "LEARNER", g.chance(0.9)))
    g.insert("user_ig_link", ["id", "user_id", "ig_id", "created_by", "created_at", "assignment_type", "is_active"],
             uil_rows)

    # ---------------------------------------------------------------- IG images
    assets, attachments = [], []

    def asset(purpose: str, folder: str, status: str) -> str:
        mid = g.token("med_")
        assets.append((mid, g.token("upl_"), admin, purpose, f"interest_group/{folder}/{g.uid()}.webp", status,
                       "PUBLIC", "image/webp", g.rng.randint(20_000, 900_000), 1440 if folder == "cover" else 512,
                       1024 if folder == "cover" else 512, f'"{g.rng.getrandbits(128):032x}"', None, admin, admin,
                       now, now))
        return mid

    for n, (ig_id, _, code) in enumerate(all_igs):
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

    # ---------------------------------------------------------------- partners, projects, media content
    partners = []
    for i, name in enumerate(["Kochi Makers", "Open Source Kerala", "Café Coders", "Women Who Build",
                              "Data Circle", "Cloud Native Kochi", "Game Devs of Malabar", "Partner Without IG"]):
        partners.append((g.uid(), name, f"community-partner/{i}.png" if i % 3 else None,
                         f"{name}: a community partner." if i % 4 else None,
                         f"https://linkedin.example.test/{i}", f"https://github.example.test/{i}" if i % 2 else None,
                         f"https://partner{i}.example.test", None if i % 3 == 0 else f"https://ig.example.test/{i}",
                         *audit[2:], *audit[:2]))
    g.insert("community_partner", ["id", "name", "logo_key", "description", "linkedin", "github", "website",
                                   "instagram", "created_by", "created_at", "updated_by", "updated_at"], partners)
    partner_igs = [["AI", "WEB"], ["WEB", "CLOUD"], ["AI"], ["HW"], ["DS"], ["CLOUD"], ["GAME"], []]
    ig["HW"] = hw_id
    g.insert("ig_community_partner_link", ["id", "community_partner_id", "ig_id", "created_by", "created_at"],
             [(g.uid(), p[0], ig[code], SYSTEM_ID, now) for p, codes in zip(partners, partner_igs) for code in codes])

    projects = []
    for ig_id, name, code in all_igs:
        for k in range({"AI": 3, "HW": 2, "WEB": 1, "CLOUD": 1}.get(code, 0)):
            projects.append((g.uid(), ig_id, f"{name} impact project {k + 1}", f"What {name} built, part {k + 1}.",
                             *audit))
    g.insert("impact_project", ["id", "ig_id", "title", "description", "updated_by", "updated_at", "created_by",
                                "created_at"], projects)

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

    # ---------------------------------------------------------------- colleges, chapters, social links
    college_rows = []
    for n, org in enumerate(colleges):
        if n % 10 == 9:
            continue  # a College organization without a college row
        members = college_members[org]
        college_rows.append((g.uid(), n % 5, org, g.chance(0.7), *audit,
                             g.rng.choice(members) if members and g.chance(0.6) else None))
    g.insert("college", ["id", "level", "org_id", "verified", "updated_by", "updated_at", "created_by", "created_at",
                         "lead_id"], college_rows)

    chapters: dict[tuple[str, str], list] = {}
    for title in ("AI CampusIGLead", "WEB CampusIGLead"):
        code = title.split()[0]
        for u in holders[title]:
            key = (only_college(u), ig[code])
            if key in chapters:
                chapters[key][11] = u["id"]  # second lead of the same chapter becomes its co-lead
            else:
                chapters[key] = [g.uid(), *key, u["id"], f"{code} chapter", True, *audit[2:], *audit[:2], None, None]
    for org in colleges[:15]:
        for ig_id, _, _ in g.rng.sample(igs, 2):
            if (org, ig_id) not in chapters:
                members = college_members[org]
                chapters[(org, ig_id)] = [g.uid(), org, ig_id, g.rng.choice(members) if members else None,
                                          None, g.chance(0.85), *audit[2:], *audit[:2],
                                          "https://icons.example.test/chapter.png" if g.chance(0.3) else None, None]
    chapter_rows = [tuple(c) for c in chapters.values()]
    g.insert("campus_ig_chapter", ["id", "org_id", "ig_id", "lead_id", "description", "is_active", "created_by",
                                   "created_at", "updated_by", "updated_at", "icon_link", "co_lead_id"], chapter_rows)

    social = []
    for n, org in enumerate(colleges[:12]):
        for platform in g.rng.sample(["linkedin", "instagram", "twitter", "youtube", "website", "facebook"],
                                     1 + n % 4):
            social.append((g.uid(), org, platform, f"https://{platform}.example.test/campus-{n}", *audit[2:],
                           *audit[:2]))
    g.insert("campus_social_link", ["id", "org_id", "platform", "url", "created_by", "created_at", "updated_by",
                                    "updated_at"], social)

    # ---------------------------------------------------------------- learning circles
    circles, members_rows = [], []
    for n in range(max(40, n_users // 40)):
        org = g.rng.choice(colleges) if g.chance(0.9) else None
        cid = g.uid()
        circles.append((cid, f"Circle {n}: {g.rng.choice(TOPICS)}"[:100], "We meet weekly.", f"circle-{n}",
                        f"W1LC{n:05d}", g.rng.choice(all_igs)[0], org, now, g.rng.choice(active_ids),
                        g.at(-400, -1), g.rng.randint(0, 60) * 50, n + 1))
        pool_ = college_members[org] if org and len(college_members[org]) >= 2 else active_ids
        for k, uid_ in enumerate(g.rng.sample(pool_, min(len(pool_), g.rng.randint(2, 8)))):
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

    # ---------------------------------------------------------------- events
    categories = [(g.uid(), name, f"{name} events" if i % 2 else None, g.rng.choice(igs)[0], "event", SYSTEM_ID,
                   SYSTEM_ID, now, now)
                  for i, name in enumerate(["Hackathons", "Workshops", "Tech Talks", "Café Meetups", "Competitions",
                                            "Bootcamps", "Community", "Careers"])]
    g.insert("categories", ["id", "name", "description", "entity_id", "entity_type", "created_by", "updated_by",
                            "created_at", "updated_at"], categories)
    company_orgs = [c["org_id"] for c in verified_companies]
    chapter_list = [c for c in chapter_rows if c[5]]

    def scoped(scope: str) -> dict:
        """scope and organiser columns that fit together."""
        e = dict(scope=scope)
        if scope == "global":
            kind = g.weighted([("admin", 45), ("global_ig", 40), ("partner", 10), ("company", 5)])
            e["organiser_type"] = kind
            if kind == "global_ig":
                e["organiser_ig_id"] = g.rng.choice(all_igs)[0]
            elif kind == "partner":
                e["organiser_org_id"] = g.rng.choice(communities)
            elif kind == "company":
                e["organiser_org_id"] = g.rng.choice(company_orgs)
        elif scope == "campus":
            org = g.rng.choice(colleges)
            e.update(organiser_type="campus", scope_org_id=org, organiser_org_id=org)
        elif scope == "ig":
            ig_id = g.rng.choice(all_igs)[0]
            e.update(organiser_type="global_ig", scope_ig_id=ig_id, organiser_ig_id=ig_id)
        elif scope == "campus_ig":
            ch = g.rng.choice(chapter_list)
            e.update(organiser_type="campus_ig", scope_org_id=ch[1], scope_ig_id=ch[2], scope_ci_id=ch[0],
                     organiser_ig_id=ch[2], organiser_ci_id=ch[0])
        else:
            org = g.rng.choice(company_orgs)
            e.update(organiser_type="company", scope_org_id=org, organiser_org_id=org)
        return e

    def window(status: str) -> tuple[dt.datetime, dt.datetime]:
        hours = g.rng.choice([1, 2, 3, 4, 6, 8]) if g.chance(0.8) else g.rng.choice([24, 36, 48, 72])
        if status == "completed":
            start = g.at(-400, -4)
        elif status == "ongoing" or (status == "published" and g.chance(0.15)):
            start = g.at(-3, -0.1)
            return start, max(start + dt.timedelta(hours=hours), now + dt.timedelta(hours=g.rng.randint(1, 96)))
        elif status == "published":
            start = g.at(0.1, 200) if g.chance(0.8) else g.at(-60, -2)  # past "published": hidden by end >= now
        else:
            start = g.at(-200, 200)
        return start, start + dt.timedelta(hours=hours)

    events, collabs, interests = [], [], []

    def event(slug: str, status: str, scope: str, when=None, **over) -> str:
        eid = g.uid()
        n = len(events)
        start, end = when or window(status)
        e = dict(id=eid, slug=slug, status=status, start_datetime=start, end_datetime=end,
                 event_type=g.rng.choice(EVENT_TYPES), event_scope=g.rng.choice(["maker", "coder", "manager",
                                                                                 "creative"]),
                 venue_type=g.rng.choice(["physical", "online", "hybrid"]), is_featured=g.chance(0.08),
                 min_karma=g.rng.choice([0, 50, 100, 500, 1000]) if g.chance(0.25) else None,
                 category_id=g.rng.choice(categories)[0] if g.chance(0.6) else None,
                 tags=None if g.chance(0.1) else json.dumps(g.rng.sample(TAGS, g.rng.randint(0, 3))),
                 cover_image=g.weighted([(f"events/cover/w1-{n}.webp", 4), (f"https://cdn.example.test/ev/{n}.png", 2),
                                         (None, 4)]),
                 banner_image=f"events/banner/w1-{n}.webp" if g.chance(0.3) else None,
                 user_limit=g.rng.randint(5, 50) * 10 if g.chance(0.3) else 0, deleted_at=None,  # 0: no limit
                 registration_url=f"https://register.example.test/{slug}" if g.chance(0.4) else None,
                 created_by=g.rng.choice(active_ids))
        e.update(scoped(scope) if "organiser_type" not in over else {"scope": scope})
        e.update(over)
        topic = g.rng.choice(TOPICS)
        e["name"] = f"{topic} {n}"[:75]
        e["title"] = e.get("title") or f"{topic} — {e['event_type'].replace('_', ' ')} {n}"
        e["description"] = f"{topic}: {e['status']} {e['scope']} event." if g.chance(0.9) else None
        e["ig_id"] = e.get("scope_ig_id") or e.get("organiser_ig_id")
        if e["registration_url"] and g.chance(0.7):
            e["registration_deadline"] = e["start_datetime"] - dt.timedelta(days=g.rng.randint(0, 10))
        if e["venue_type"] in ("online", "hybrid"):
            e["venue_online_link"] = f"https://meet.example.test/{slug}"
            e["venue_platform"] = g.rng.choice(["Google Meet", "Zoom", "Discord"])
        if e["venue_type"] in ("physical", "hybrid"):
            e["venue_city"] = g.rng.choice(CITIES)
            e["venue_address"] = f"Hall {n % 9 + 1}, {e['venue_city']}"
            e["venue_maps_url"] = f"https://maps.google.com/?q={e['venue_city']}"
        e["mentor_review_status"] = "PENDING"  # the column default, which every dev event has
        if status == "rejected":
            e.update(mentor_review_status="REJECTED", reviewed_by=admin, reviewed_at=now - dt.timedelta(days=1),
                     review_feedback="Needs a clearer agenda.")
        elif status in ("published", "ongoing", "completed") and e["ig_id"] and g.chance(0.3):
            e.update(mentor_review_status="APPROVED", reviewed_by=admin, reviewed_at=e["start_datetime"]
                     - dt.timedelta(days=3))
        e["created_at"] = min(e["start_datetime"], now) - dt.timedelta(days=g.rng.randint(1, 30))
        e["updated_at"] = now
        e["updated_by"] = e["created_by"]
        events.append(e)
        return eid

    def collab(eid: str, kind: str, entity: str, invite: str, by: str) -> None:
        collabs.append((g.uid(), eid, kind, entity, None, g.rng.choice(["Co-host", "Venue partner", None]), invite,
                        "Not this time." if invite == "rejected" else None,
                        None if invite == "pending" else now - dt.timedelta(days=1), by, by, now, now))

    def interested(eid: str, k: int) -> None:
        for uid_ in g.rng.sample(active_ids, min(k, len(active_ids))):
            interests.append((g.uid(), eid, uid_, g.at(-30, 0)))

    first_chapter = chapter_rows[0]
    ce1 = org_by_code["CE0001"]
    ev = {}
    ev["w1-upcoming-featured"] = event(
        "w1-upcoming-featured", "published", "global", (now + dt.timedelta(days=3), now + dt.timedelta(days=3, hours=3)),
        organiser_type="global_ig", organiser_ig_id=ig["AI"], is_featured=True, min_karma=100, venue_type="online",
        category_id=categories[0][0], tags=json.dumps(["ai", "community"]), cover_image="events/cover/w1-featured.webp",
        registration_url="https://register.example.test/w1-upcoming-featured", user_limit=200)
    ev["w1-ongoing"] = event("w1-ongoing", "ongoing", "global", (now - dt.timedelta(days=1), now + dt.timedelta(days=2)),
                             organiser_type="admin", venue_type="hybrid", min_karma=None, created_by=admin)
    ev["w1-published-ongoing"] = event("w1-published-ongoing", "published", "global",
                                       (now - dt.timedelta(hours=2), now + dt.timedelta(hours=4)), organiser_type="admin")
    ev["w1-published-past"] = event("w1-published-past", "published", "global",
                                    (now - dt.timedelta(days=10), now - dt.timedelta(days=10) + dt.timedelta(hours=3)))
    ev["w1-completed"] = event("w1-completed", "completed", "global",
                               (now - dt.timedelta(days=30), now - dt.timedelta(days=30) + dt.timedelta(hours=5)))
    ev["w1-campus"] = event("w1-campus", "published", "campus", (now + dt.timedelta(days=5), now + dt.timedelta(days=5, hours=2)),
                            organiser_type="campus", scope_org_id=ce1, organiser_org_id=ce1)
    ev["w1-ig"] = event("w1-ig", "published", "ig", (now + dt.timedelta(days=6), now + dt.timedelta(days=6, hours=2)),
                        organiser_type="global_ig", scope_ig_id=ig["AI"], organiser_ig_id=ig["AI"])
    ev["w1-campus-ig"] = event(
        "w1-campus-ig", "published", "campus_ig", (now + dt.timedelta(days=7), now + dt.timedelta(days=7, hours=2)),
        organiser_type="campus_ig", scope_org_id=first_chapter[1], scope_ig_id=first_chapter[2],
        scope_ci_id=first_chapter[0], organiser_ig_id=first_chapter[2], organiser_ci_id=first_chapter[0])
    ev["w1-company"] = event("w1-company", "published", "company", (now + dt.timedelta(days=8), now + dt.timedelta(days=8, hours=2)),
                             organiser_type="company", scope_org_id=company_orgs[0], organiser_org_id=company_orgs[0])
    for status in ("draft", "pending_campus_approval", "pending_approval", "pending_mentor_approval", "cancelled",
                   "rejected"):
        slug = "w1-" + status.replace("_", "-")
        ev[slug] = event(slug, status, "global", (now + dt.timedelta(days=9), now + dt.timedelta(days=9, hours=2)))
    ev["w1-deleted"] = event("w1-deleted", "published", "global", (now + dt.timedelta(days=4), now + dt.timedelta(days=4, hours=2)),
                             deleted_at=now - dt.timedelta(hours=5))
    ev["w1-min-karma-zero"] = event("w1-min-karma-zero", "published", "global",
                                    (now + dt.timedelta(days=4), now + dt.timedelta(days=4, hours=2)), min_karma=0)
    ev["w1-maker-cluster"] = event("w1-maker-cluster", "published", "global",
                                   (now + dt.timedelta(days=12), now + dt.timedelta(days=12, hours=6)),
                                   organiser_type="global_ig", organiser_ig_id=hw_id, is_featured=True)
    ev["w1-partner"] = event("w1-partner", "published", "global", (now + dt.timedelta(days=15), now + dt.timedelta(days=15, hours=2)),
                             organiser_type="partner", organiser_ig_id=None, organiser_org_id=communities[0])

    feat = ev["w1-upcoming-featured"]
    by = events[0]["created_by"]
    collab(feat, "collab_ig", ig["WEB"], "accepted", by)
    collab(feat, "collab_campus", ce1, "pending", by)
    collab(feat, "collab_company", company_orgs[1], "rejected", by)
    collab(feat, "collab_campus_ig", first_chapter[0], "accepted", by)
    collab(feat, "collab_partner", communities[1], "pending", by)
    collab(feat, "co_owner", holders["Associate"][0]["id"], "accepted", by)
    for uid_, ticket in zip(g.rng.sample(active_ids, 3), ["active", "pending", "withdrawn"]):
        collabs.append((g.uid(), feat, "user_ticket", uid_, ticket, None, None, None, None, uid_, uid_, now, now))
    interested(feat, 5)
    interested(ev["w1-ongoing"], 2)

    scopes = ["global", "campus", "ig", "campus_ig", "company"]
    grid = [(st, sc) for sc in scopes for st in STATUSES]  # every scope with every status, once
    for i in range(len(events), max(200, n_users // 10)):
        k = i - len(SHOWCASE)
        status = grid[k][0] if k < len(grid) else g.weighted([("published", 40), ("completed", 20), ("ongoing", 6), ("draft", 8), ("cancelled", 6),
                             ("pending_approval", 6), ("pending_campus_approval", 4),
                             ("pending_mentor_approval", 4), ("rejected", 6)])
        scope = grid[k][1] if k < len(grid) else g.weighted([("global", 40), ("campus", 20), ("ig", 20),
                                                              ("campus_ig", 10), ("company", 10)])
        eid = event(f"w1-event-{i}", status, scope, deleted_at=now - dt.timedelta(days=2) if g.chance(0.03) else None)
        e = events[-1]
        if g.chance(0.2):
            kinds = g.rng.sample(["collab_ig", "collab_campus", "collab_company", "collab_campus_ig", "co_owner"],
                                 g.rng.randint(1, 3))
            entity = {"collab_ig": lambda: g.rng.choice(all_igs)[0], "collab_campus": lambda: g.rng.choice(colleges),
                      "collab_company": lambda: g.rng.choice(company_orgs),
                      "collab_campus_ig": lambda: g.rng.choice(chapter_rows)[0],
                      "co_owner": lambda: g.rng.choice(active_ids)}
            for kind in kinds:
                collab(eid, kind, entity[kind](), g.weighted([("accepted", 6), ("pending", 3), ("rejected", 1)]),
                       e["created_by"])
        if g.chance(0.3):
            interested(eid, g.rng.randint(1, 8))
    counts: dict[str, int] = defaultdict(int)
    for row in interests:
        counts[row[1]] += 1
    collab_events = {c[1] for c in collabs if c[2].startswith("collab_")}
    cols = ["id", "name", "description", "updated_by", "updated_at", "created_by", "created_at", "title", "slug",
            "ig_id", "mentor_review_status", "reviewed_by", "reviewed_at", "review_feedback", "cover_image",
            "banner_image", "category_id", "status", "start_datetime", "end_datetime", "registration_url",
            "registration_deadline", "min_karma", "venue_type", "venue_address", "venue_maps_url",
            "venue_online_link", "venue_platform", "scope", "scope_org_id", "scope_ig_id", "scope_ci_id",
            "event_type", "organiser_type", "organiser_ig_id", "organiser_org_id", "organiser_ci_id", "event_scope",
            "is_featured", "is_collaboration", "interest_count", "tags", "user_limit", "deleted_at", "venue_city"]
    assert [e["slug"] for e in events[:len(SHOWCASE)]] == SHOWCASE
    for e in events:
        e["is_collaboration"] = e["id"] in collab_events
        e["interest_count"] = counts[e["id"]]
    g.insert("events", cols, [tuple(e.get(c) for c in cols) for e in events])
    g.insert("events_connection", ["id", "event_id", "entity_type", "entity_id", "ticket_status", "role_label",
                                   "invite_status", "rejection_reason", "responded_at", "created_by", "updated_by",
                                   "created_at", "updated_at"], collabs)
    g.insert("events_interest", ["id", "event_id", "user_id", "expressed_at"], interests)

    task_rows = []
    for k, eid in enumerate([feat, feat, feat, ev["w1-ongoing"]]):
        task_rows.append((g.uid(), f"#w1-event-task-{k}", None, f"Event task {k}", "Show up and build.", 50, None,
                          event_type_id, None, None, True, False, 0, SYSTEM_ID, now, SYSTEM_ID, now, False, eid,
                          "active", "approved"))
    g.insert("task_list", ["id", "hashtag", "discord_link", "title", "description", "karma", "channel_id", "type_id",
                           "level_id", "ig_id", "active", "variable_karma", "usage_count", "updated_by", "updated_at",
                           "created_by", "created_at", "is_deleted", "event_id", "status", "approval_status"],
             task_rows)

    # ---------------------------------------------------------------- jobs and hiring
    jobs, rules = [], []
    for n in range(max(40, n_users // 100)):
        company = companies[n % len(companies)]
        status = JOB_STATUSES[n] if n < len(JOB_STATUSES) else "Active" if n == len(JOB_STATUSES) else \
            g.weighted([("Active", 50), ("Draft", 8), ("Closed", 8), ("Expired", 8), ("Pending Approval", 8),
                        ("Needs Revision", 6), ("Rejected", 6)])
        kind = g.rng.choice(["Hybrid", "Full-Time", "Remote", "Part-Time", "Internship", "Gig"])
        expires = (g.at(-30, -1) if n == len(JOB_STATUSES)  # Active at a verified company, but expired
                   else g.weighted([(g.at(1, 90), 7), (g.at(-60, -1), 2), (None, 1)]) if status == "Active"
                   else g.at(-90, -1) if status == "Expired" else g.at(-30, 90) if g.chance(0.7) else None)
        approved = status in ("Active", "Closed", "Expired")
        created = g.at(-120, -1)
        jid = g.uid()
        jobs.append((jid, company["id"], f"{g.rng.choice(['Backend', 'Frontend', 'ML', 'Design', 'QA'])} "
                     f"{kind.lower()} role {n}", g.rng.choice(["0-1 years", "1-3 years", "Fresher", None]),
                     "Build things with us." if g.chance(0.9) else None, g.rng.choice(CITIES + ["Remote", None]),
                     g.rng.choice(["3-5 LPA", "6-10 LPA", None]), kind, created, now, status, g.chance(0.05),
                     g.rng.randint(1, 6) if kind == "Internship" else None, "months" if kind == "Internship" else None,
                     f"{g.rng.randint(2, 9) * 100}.00" if kind == "Gig" else None,
                     json.dumps(["MVP", "Docs"]) if kind == "Gig" else None,
                     f"{g.rng.randint(5, 30)}000/month" if kind in ("Internship", "Gig") else None,
                     g.rng.choice(["Yes", "No"]) if kind == "Internship" else None, g.rng.randint(0, 500),
                     company["company_user_id"], company["company_user_id"], admin if approved else None,
                     created + dt.timedelta(days=1) if approved else None,
                     "Salary range missing." if status in ("Rejected", "Needs Revision") else None, expires))
        if g.chance(0.5):
            for rule in g.rng.sample(["min_karma", "max_karma", "min_level", "max_level", "skill", "degree"],
                                     g.rng.randint(1, 3)):
                value = {"min_karma": str(g.rng.randint(1, 20) * 50), "max_karma": str(g.rng.randint(40, 100) * 100),
                         "min_level": str(g.rng.randint(1, 4)), "max_level": str(g.rng.randint(4, 7)),
                         "skill": g.uid(), "degree": "B.Tech"}[rule]
                rules.append((g.uid(), jid, rule, value, created, created))
    g.insert("company_jobs", ["id", "company_id", "title", "experience", "job_description", "location",
                              "salary_range", "job_type", "created_at", "updated_at", "status", "is_deleted",
                              "duration_value", "duration_unit", "hourly_rate", "deliverables", "stipend",
                              "certificate_provided", "total_views", "created_by", "updated_by", "approved_by",
                              "approved_at", "rejection_reason", "expires_at"], jobs)
    g.insert("company_job_rules", ["id", "job_id", "rule_type", "rule_value", "created_at", "updated_at"], rules)

    hiring = []
    for n in range(max(30, n_users // 100)):
        last = today + dt.timedelta(days=0 if n == 0 else -1 if n == 1 else g.rng.randint(-120, 90))
        posted = last - dt.timedelta(days=g.rng.randint(5, 60))
        at = dt.datetime.combine(posted, dt.time(9, 0))
        hiring.append((g.uid(), posted if n % 7 else None, g.rng.choice(["SDE Intern", "Designer", "Data Analyst",
                                                                          "Community Manager", "DevOps Engineer"]),
                       f"Company {n % 10}", f"Hiring {n}: {g.rng.choice(TOPICS)}" if n % 5 else None,
                       g.rng.choice(CITIES + ["Remote", None]), last, f"https://apply.example.test/{n}",
                       f"https://jd.example.test/{n}" if n % 2 else None, g.rng.choice(["3 months", "6 months", None]),
                       g.rng.choice(["10k/month", "Unpaid", None]), g.rng.randint(1, 10) if n % 3 else None,
                       "More details inside." if n % 4 == 0 else None, admin, at, admin, at))
    g.insert("hiring", ["id", "posted_date", "role", "organization", "title", "location", "lastdate", "applylink",
                        "jdlink", "duration", "remuneration", "vacancies", "extracontent", "created_by_id",
                        "created_at", "updated_by_id", "updated_at"], hiring)

    # ---------------------------------------------------------------- mentorship sessions
    sessions, participants = [], []
    by_scope = [gr for gr in grants if gr["scope_type"] == "IG_MENTOR" and gr["scope_id"] == ig["AI"]] or grants

    def session(gr_mentor: str, scope_type: str, entity: str, status: str, bucket: int, title: str,
                with_mentor: bool = True) -> None:
        sid = g.uid()
        start = {0: g.at(-60, -1), 1: now - dt.timedelta(minutes=30), 2: g.at(1, 60)}[bucket]
        mode = g.rng.choice(["ONLINE", "OFFLINE", "HYBRID"])
        mentees = g.rng.sample(active_ids, g.rng.randint(0, 4))
        sessions.append((sid, entity, title, "Bring questions." if g.chance(0.7) else None, mode, start,
                         start + dt.timedelta(hours=1), f"https://meet.example.test/s-{len(sessions)}"
                         if mode != "OFFLINE" else None, "Room 2" if mode != "ONLINE" else None, status, gr_mentor,
                         now - dt.timedelta(days=2), gr_mentor, now,
                         admin if status in ("SCHEDULED", "COMPLETED") else None,
                         now - dt.timedelta(days=1) if status in ("SCHEDULED", "COMPLETED") else None,
                         mentees[0] if mentees and status in ("REQUESTED", "PENDING_APPROVAL") else None,
                         g.rng.choice([None, 10, 25]), g.chance(0.03), SESSION_TYPE[scope_type]))
        if with_mentor:
            participants.append((g.uid(), sid, gr_mentor, "MENTOR", "ATTENDED" if status == "COMPLETED" else "INVITED",
                                 now))
        for m in mentees:
            if m != gr_mentor:
                participants.append((g.uid(), sid, m, "MENTEE", g.rng.choice(["ATTENDED", "ABSENT"])
                                     if status == "COMPLETED" else "INVITED", now))

    showcase = by_scope[0]
    for bucket in range(3):
        for status in SESSION_STATUSES:
            session(showcase["mentor_id"], showcase["scope_type"], showcase["scope_id"], status, bucket,
                    f"W1 showcase {status.lower()} {['past', 'now', 'next'][bucket]}")
    session(grant_only["id"], "IG_MENTOR", ig["AI"], "SCHEDULED", 2, "W1 showcase grant-only upcoming")
    session(grant_only["id"], "IG_MENTOR", ig["AI"], "COMPLETED", 0, "W1 showcase grant-only past")
    for n in range(max(72, n_users // 50)):
        gr = g.rng.choice(grants)
        session(gr["mentor_id"], gr["scope_type"], gr["scope_id"], SESSION_STATUSES[n % 6], g.rng.randint(0, 2),
                f"Session {n}", with_mentor=n % 7 != 0)
    g.insert("mentorship_session", ["id", "entity_id", "title", "description", "mode", "starts_at", "ends_at",
                                    "meeting_link", "venue", "status", "created_by", "created_at", "updated_by",
                                    "updated_at", "approved_by", "approved_at", "requested_by", "max_participants",
                                    "is_deleted", "session_type"], sessions)
    g.insert("mentorship_session_user_link", ["id", "session_id", "user_id", "participant_role",
                                              "attendance_status", "created_at"], participants)

    # ---------------------------------------------------------------- TOP100 board (top100/leaderboard)
    # Last in the script, so adding it changed no id made above. Two TOP100 tasks; a participant
    # counts only with an approved proposal. Participants 0 and 1 tie on karma and time (the id
    # decides); every sixth has no proposal; one proposal is unapproved; one participant is suspended.
    proposal, build_task = g.uid(), g.uid()
    g.insert("task_list", ["id", "hashtag", "discord_link", "title", "description", "karma", "channel_id", "type_id",
                           "level_id", "ig_id", "active", "variable_karma", "usage_count", "updated_by", "updated_at",
                           "created_by", "created_at", "is_deleted", "event_id", "status", "approval_status",
                           "event"],
             [(proposal, TOP100_PROPOSAL, None, "TOP100 problem proposal", None, 200, None, event_type_id, None,
               None, True, False, 0, *audit, False, None, "active", "approved", "TOP100"),
              (build_task, "#thc-build", None, "TOP100 build", None, 100, None, event_type_id, None, None, True,
               False, 0, *audit, False, None, "active", "approved", "TOP100")])
    suspended = [u for u in users[1:] if u["suspended_at"] is not None]
    people = g.rng.sample(active_ids, 23) + [suspended[0]["id"]] if suspended else g.rng.sample(active_ids, 24)
    top_rows = []
    tie_time = g.at(-20, -1)
    for n, uid_ in enumerate(people):
        times = [tie_time] * 3 if n < 2 else [g.at(-60, -1) for _ in range(3)]
        if n % 6 != 5:
            top_rows.append((g.uid(), uid_, 200, proposal, True, n != 7, SYSTEM_ID, times[0], SYSTEM_ID, times[0],
                             "PENDING"))
        for k in range(1 if n < 2 else n % 4):
            top_rows.append((g.uid(), uid_, 100, build_task, True, True, SYSTEM_ID, times[1 + k % 2], SYSTEM_ID,
                             times[1 + k % 2], "PENDING"))
        top_rows.append((g.uid(), uid_, 100, build_task, True, False, SYSTEM_ID, times[2], SYSTEM_ID, times[2],
                         "PENDING"))  # never approved: not counted
    g.insert("karma_activity_log", ["id", "user_id", "karma", "task_id", "peer_approved", "appraiser_approved",
                                    "updated_by", "updated_at", "created_by", "created_at", "mentor_review_status"],
             top_rows)


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--seed", type=int, required=True)
    p.add_argument("--users", type=int, default=3000)
    p.add_argument("--today", type=dt.date.fromisoformat, default=dt.datetime.now(dt.timezone.utc).date(),
                   help="UTC date the data is relative to; pass the one given to seed.py")
    a = p.parse_args()
    base = Base(a.seed, a.today)
    seed.build(base, a.users)
    g = Gen(a.seed, base.now)
    build(g, base, a.users)
    w = sys.stdout.write
    w("SET NAMES utf8mb4;\nSET FOREIGN_KEY_CHECKS=0;\nSET UNIQUE_CHECKS=0;\nSET autocommit=0;\n")
    for t in TABLES:
        w(f"DELETE FROM `{t}`;\n")
    w("DELETE FROM `system_setting` WHERE `key` LIKE 'app\\_%';\n")
    w("\n".join(g.out))
    w("\nCOMMIT;\nSET FOREIGN_KEY_CHECKS=1;\nSET UNIQUE_CHECKS=1;\n")


if __name__ == "__main__":
    main()
