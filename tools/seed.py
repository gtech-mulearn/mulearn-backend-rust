#!/usr/bin/env python3
"""Deterministic synthetic dataset for the parity harness and the load benchmark.

Writes SQL to stdout for a database that already has the backend's schema (mu_bench). Same seed,
same --users and same --today give byte-identical SQL, so a parity run can be repeated exactly.

The data is shaped to hit the edge cases the legacy code has to handle: wallet ties on karma and
on updated_at, users with no wallet, no settings row or no college, suspended users, students out
of the guild, unapproved and negative karma, karma in this month and last month, accented names
(MySQL's utf8mb4_0900_ai_ci folds accents and case, Python's casefold does not), mentors with and
without completed sessions, and tasks of every bucket the profile's karma breakdown knows.

Usage:
    python3 tools/seed.py --seed 1 --users 3000 | mysql mu_bench
"""

from __future__ import annotations

import argparse
import datetime as dt
import random
import sys
import uuid

SYSTEM_ID = "00000000-0000-4000-8000-000000000001"

FIRST = ["Anjali", "Arjun", "José", "Zoë", "Meera", "Rahul", "Niño", "Aisha", "Kiran", "Fathima",
         "Ömer", "Devika", "Sreya", "Adithya", "Renée", "Gokul", "Amal", "Diya", "Nikhil", "Ann"]
LAST = ["Nair", "Menon", "Pillai", "García", "Thomas", "Kurian", "Müller", "Varghese", "Das",
        "Joseph", "Kumar", "Núñez", "Raj", "Mathew", "Sebastian", "Krishnan"]
IGS = [("Web Development", "WEB"), ("Mobile Development", "MOB"), ("Artificial Intelligence", "AI"),
       ("Cyber Security", "CYB"), ("UI/UX", "UIUX"), ("Internet of Things", "IOT"),
       ("Product Management", "PM"), ("Data Science", "DS"), ("Blockchain", "BC"),
       ("Game Development", "GAME"), ("Cloud & DevOps", "CLOUD"), ("Créative Design", "CRE")]
LEVEL_KARMA = [20, 200, 800, 1600, 1600, 1600, 1600]
TFP = ["#tfp2.0-scratch", "#tfp2.0-command-line", "#tfp2.0-git-github"]
WADHWANI = ["#lp24-interpersonalskills", "#lp24-professional", "#lp24-obtainanappropriatejob",
            "#ge-speaking-listening", "#ge-problemsolving", "#cl-entrp-customer", "#cl-entrp-mindset",
            "#cl-entrp-intro"]
SOCIALS = ["github", "facebook", "instagram", "linkedin", "dribble", "behance", "stackoverflow",
           "medium", "hackerrank"]
ROLES = ["Student", "Mentor", "Enabler", "Lead Enabler", "Admins", "Campus Lead", "Intern",
         "Intern Lead", "Mulearner"]


class Gen:
    """All randomness flows through one seeded Random, so output depends only on the arguments."""

    def __init__(self, seed: int, today: dt.date):
        self.rng = random.Random(seed)
        self.now = dt.datetime.combine(today, dt.time(12, 0, 0))
        self.month_start = dt.datetime(today.year, today.month, 1)
        last = self.month_start - dt.timedelta(days=1)
        self.last_month_start = dt.datetime(last.year, last.month, 1)
        self.out: list[str] = []

    def uid(self) -> str:
        return str(uuid.UUID(int=self.rng.getrandbits(128), version=4))

    def chance(self, p: float) -> bool:
        return self.rng.random() < p

    def when(self, days_back: int) -> dt.datetime:
        return self.now - dt.timedelta(seconds=self.rng.randint(60, days_back * 86400))

    def karma_time(self) -> dt.datetime:
        """30% this month, 15% last month, the rest up to 180 days back."""
        r = self.rng.random()
        if r < 0.30:
            span = int((self.now - self.month_start).total_seconds()) - 60
            return self.month_start + dt.timedelta(seconds=self.rng.randint(0, max(span, 1)))
        if r < 0.45:
            span = int((self.month_start - self.last_month_start).total_seconds()) - 1
            return self.last_month_start + dt.timedelta(seconds=self.rng.randint(0, span))
        return self.when(180)

    def insert(self, table: str, cols: list[str], rows: list[tuple]) -> None:
        for i in range(0, len(rows), 1000):
            chunk = rows[i:i + 1000]
            values = ",\n".join("(" + ",".join(sql(v) for v in row) + ")" for row in chunk)
            self.out.append(f"INSERT INTO `{table}` ({','.join(f'`{c}`' for c in cols)}) VALUES\n{values};")


def sql(v) -> str:
    if v is None:
        return "NULL"
    if isinstance(v, bool):
        return "1" if v else "0"
    if isinstance(v, (int, float)):
        return repr(v)
    if isinstance(v, dt.datetime):
        return f"'{v:%Y-%m-%d %H:%M:%S}'"
    if isinstance(v, dt.date):
        return f"'{v:%Y-%m-%d}'"
    return "'" + str(v).replace("\\", "\\\\").replace("'", "''") + "'"


def build(g: Gen, n_users: int) -> None:
    now = g.now
    audit = lambda: (SYSTEM_ID, now, SYSTEM_ID, now)  # noqa: E731 - updated_by/at, created_by/at

    # ---------------------------------------------------------------- geography and reference rows
    country = g.uid()
    g.insert("country", ["id", "name", "updated_by", "updated_at", "created_by", "created_at"],
             [(country, "India", *audit())])
    states = [(g.uid(), n) for n in ("Kerala", "Tamil Nadu", "Karnataka")]
    g.insert("state", ["id", "name", "country_id", "updated_by", "updated_at", "created_by", "created_at"],
             [(s, n, country, *audit()) for s, n in states])
    zones = [(g.uid(), f"{n} {d}", s) for s, n in states for d in ("North", "South")]
    g.insert("zone", ["id", "name", "state_id", "updated_by", "updated_at", "created_by", "created_at"],
             [(z, n, s, *audit()) for z, n, s in zones])
    districts = [(g.uid(), f"District {i}", zones[i % len(zones)][0]) for i in range(30)]
    g.insert("district", ["id", "name", "zone_id", "updated_by", "updated_at", "created_by", "created_at"],
             [(d, n, z, *audit()) for d, n, z in districts])
    departments = [g.uid() for _ in range(10)]
    g.insert("department", ["id", "title", "updated_by", "updated_at", "created_by", "created_at"],
             [(d, f"Department {i}", *audit()) for i, d in enumerate(departments)])

    roles = {title: g.uid() for title in ROLES + [name for name, _ in IGS]}
    g.insert("role", ["id", "title", "description", "updated_by", "updated_at", "created_by", "created_at",
                      "is_execom_role"],
             # Django gives the role it makes with each interest group this description.
             [(rid, title, f"{title} Interest Group Member" if title in dict(IGS) else None, *audit(), False)
              for title, rid in roles.items()])

    levels = [(g.uid(), i + 1, f"Level {i + 1}", LEVEL_KARMA[i]) for i in range(7)]
    g.insert("level", ["id", "level_order", "name", "karma", "created_by", "created_at", "updated_by",
                       "updated_at"],
             [(lid, order, name, karma, SYSTEM_ID, now, SYSTEM_ID, now) for lid, order, name, karma in levels])

    igs = [(g.uid(), name, code) for name, code in IGS]
    g.insert("interest_group", ["id", "name", "code", "category", "updated_by", "updated_at", "created_by",
                                "created_at", "status"],
             [(i, n, c, "coder", *audit(), "active") for i, n, c in igs])

    types = [(g.uid(), t) for t in ("General", "Learning", "Social", "Event", "Intern")]
    g.insert("task_type", ["id", "title", "updated_by", "updated_at", "created_by", "created_at", "is_active"],
             [(t, n, *audit(), True) for t, n in types])
    channels = [(g.uid(), f"channel-{i}", str(900000000000000000 + i)) for i in range(4)]
    g.insert("channel", ["id", "name", "discord_id", "updated_by", "updated_at", "created_by", "created_at"],
             [(c, n, d, *audit()) for c, n, d in channels])

    # ---------------------------------------------------------------- organizations
    n_colleges = max(20, n_users // 100)
    orgs = []  # (id, title, code, type, district)
    for i in range(n_colleges):
        accent = "é" if i % 7 == 0 else "e"
        orgs.append((g.uid(), f"Colleg{accent} of Engineering {i}", f"CE{i:04d}", "College",
                     g.rng.choice(districts)[0]))
    for kind, code, count in (("Company", "CMP", 10), ("Community", "CMY", 10), ("School", "SCH", 5)):
        for i in range(count):
            orgs.append((g.uid(), f"{kind} {i}", f"{code}{i:03d}", kind,
                         g.rng.choice(districts)[0] if g.chance(0.8) else None))
    colleges = [o for o in orgs if o[3] == "College"]
    companies = [o for o in orgs if o[3] == "Company"]
    communities = [o for o in orgs if o[3] == "Community"]
    g.insert("organization", ["id", "title", "code", "org_type", "district_id", "updated_by", "updated_at",
                              "created_by", "created_at", "cached_total_karma", "cached_member_count"],
             [(o, t, c, k, d, *audit(), g.rng.randint(0, 40) * 50, g.rng.randint(0, 300))
              for o, t, c, k, d in orgs])

    # ---------------------------------------------------------------- users
    users = []  # dicts, index 0 is the system user
    sys_user = dict(id=SYSTEM_ID, name="System", muid="system@mulearn", guild=False, suspended=False)
    users.append(sys_user)
    for i in range(n_users):
        first, last = g.rng.choice(FIRST), g.rng.choice(LAST)
        users.append(dict(
            id=g.uid(), name=f"{first} {last}", muid=f"{first.lower()}-{last.lower()}-{i}@mulearn",
            guild=g.chance(0.9), suspended=g.chance(0.01), created=g.when(720),
        ))
    sys_user["created"] = now - dt.timedelta(days=1000)
    g.insert("user", ["id", "full_name", "muid", "email", "mobile", "gender", "dob", "admin", "exist_in_guild",
                      "created_at", "district_id", "suspended_at", "suspended_by"],
             [(u["id"], u["name"], u["muid"], f"user{i}@example.test",
               f"9{i:09d}" if g.chance(0.7) else None,
               g.rng.choice(["Male", "Female", "Other", None]),
               dt.date(2000 + g.rng.randint(0, 6), g.rng.randint(1, 12), g.rng.randint(1, 28)) if g.chance(0.8) else None,
               False, u["guild"], u["created"], g.rng.choice(districts)[0] if g.chance(0.6) else None,
               now - dt.timedelta(days=3) if u["suspended"] else None,
               SYSTEM_ID if u["suspended"] else None)
              for i, u in enumerate(users)])
    people = users[1:]

    # roles: one main role each (most are students), a few extra roles
    role_rows = []
    for u in people:
        r = g.rng.random()
        main = ("Student" if r < 0.85 else "Mentor" if r < 0.89 else "Enabler" if r < 0.92
                else "Intern" if r < 0.94 else "Lead Enabler" if r < 0.95 else None)
        u["roles"] = []
        if main:
            u["roles"].append(main)
            role_rows.append((g.uid(), u["id"], roles[main], g.chance(0.95), SYSTEM_ID, u["created"], None,
                              True, True))
        if main == "Student" and g.chance(0.03):
            u["roles"].append("Mentor")
            role_rows.append((g.uid(), u["id"], roles["Mentor"], True, SYSTEM_ID, u["created"], None, True, False))
        if g.chance(0.01):
            u["roles"].append("Campus Lead")
            role_rows.append((g.uid(), u["id"], roles["Campus Lead"], g.chance(0.5), SYSTEM_ID, u["created"],
                              None, g.chance(0.9), False))
    people[0]["roles"].append("Admins")
    role_rows.append((g.uid(), people[0]["id"], roles["Admins"], True, SYSTEM_ID, now, None, True, False))
    g.insert("user_role_link", ["id", "user_id", "role_id", "verified", "created_by", "created_at", "ig_id",
                                "is_active", "is_primary"], role_rows)

    settings_rows = [(g.uid(), u["id"], g.chance(0.7), *audit(), g.chance(0.5), "learner")
                     for u in people if g.chance(0.98)]
    g.insert("user_settings", ["id", "user_id", "is_public", "updated_by", "updated_at", "created_by",
                               "created_at", "is_userterms_approved", "active_persona"], settings_rows)

    # wallets: coarse karma and a small set of update times make plenty of exact ties
    tie_times = [now - dt.timedelta(hours=h) for h in range(1, 9)]
    wallet_rows = []
    for u in people:
        if not g.chance(0.97):
            continue
        karma = int(g.rng.paretovariate(1.3) * 20) // 10 * 10
        updated = g.rng.choice(tie_times) if g.chance(0.5) else g.when(200)
        created = u["created"] if g.chance(0.8) else g.rng.choice(tie_times[:2])
        u["karma"] = karma
        wallet_rows.append((g.uid(), u["id"], karma, updated, 0.0, SYSTEM_ID, updated, SYSTEM_ID, created))
    g.insert("wallet", ["id", "user_id", "karma", "karma_last_updated_at", "coin", "updated_by", "updated_at",
                        "created_by", "created_at"], wallet_rows)

    # organization links
    link_rows = []
    for u in people:
        if "Student" in u["roles"] and g.chance(0.95):
            for org in g.rng.sample(colleges, 2 if g.chance(0.05) else 1):
                link_rows.append((g.uid(), u["id"], org[0], g.rng.choice(departments) if g.chance(0.7) else None,
                                  str(g.rng.randint(2024, 2030)), g.chance(0.9), False, SYSTEM_ID, g.when(700)))
        if ("Mentor" in u["roles"] or "Enabler" in u["roles"]) and g.chance(0.5):
            link_rows.append((g.uid(), u["id"], g.rng.choice(companies)[0], None, None, True, False, SYSTEM_ID,
                              g.when(700)))
        if g.chance(0.1):
            link_rows.append((g.uid(), u["id"], g.rng.choice(communities)[0], None, None, True, False, SYSTEM_ID,
                              g.when(700)))
    g.insert("user_organization_link", ["id", "user_id", "org_id", "department_id", "graduation_year", "verified",
                                        "is_alumni", "created_by", "created_at"], link_rows)

    # ---------------------------------------------------------------- events and tasks
    events = [g.uid() for _ in range(4)]
    g.insert("events", ["id", "name", "title", "slug", "status", "start_datetime", "end_datetime", "event_type",
                        "organiser_type", "created_by", "updated_by", "created_at", "updated_at"],
             [(e, f"Event {i}", f"Event {i}", f"event-{i}", "published", now, now + dt.timedelta(hours=3),
               ["hackathon", "workshop", "webinar", "meetup"][i], "admin", SYSTEM_ID, SYSTEM_ID, now, now)
              for i, e in enumerate(events)])
    interns = [u for u in people if "Intern" in u["roles"]]
    tasks = []  # (id, hashtag, karma, active, level, ig, event, creator)
    hashtags = [f"#task-{i}" for i in range(140)] + TFP + WADHWANI + [f"#social_{s}" for s in SOCIALS] + \
               ["#intern-daily-log", "#intern-standup", "#intern-demo"]
    for tag in hashtags:
        level = g.rng.choice(levels)[0] if g.chance(0.7) else None
        ig = g.rng.choice(igs)[0] if g.chance(0.4) else None
        event = g.rng.choice(events) if g.chance(0.05) else None
        creator = g.rng.choice(interns)["id"] if interns and g.chance(0.05) else SYSTEM_ID
        karma = 20 if tag.startswith("#social_") else g.rng.randint(1, 20) * 10
        tasks.append((g.uid(), tag, karma, g.chance(0.85), level, ig, event, creator))
    g.insert("task_list", ["id", "hashtag", "discord_link", "title", "description", "karma", "channel_id",
                           "type_id", "level_id", "ig_id", "active", "variable_karma", "usage_count",
                           "updated_by", "updated_at", "created_by", "created_at", "is_deleted", "event_id",
                           "status", "approval_status"],
             [(t, tag, f"https://discord.test/{tag[1:]}" if g.chance(0.5) else None, f"Task {tag[1:]}"[:75],
               "Do the thing" if g.chance(0.6) else None, karma,
               g.rng.choice(channels)[0] if g.chance(0.6) else None, g.rng.choice(types)[0], level, ig, active,
               False, 0, SYSTEM_ID, now, creator, now, False, event, "active", "approved")
              for t, tag, karma, active, level, ig, event, creator in tasks])

    # ---------------------------------------------------------------- karma
    kal_rows = []
    for u in people:
        for _ in range(int(g.rng.expovariate(1 / 8))):
            task = g.rng.choice(tasks)
            r = g.rng.random()
            approved = True if r < 0.85 else (None if r < 0.95 else False)
            karma = -g.rng.randint(1, 5) * 10 if g.chance(0.02) else task[2]
            at = g.karma_time()
            kal_rows.append((g.uid(), u["id"], karma, task[0], approved, approved, SYSTEM_ID, at, SYSTEM_ID, at,
                             "PENDING"))
    g.insert("karma_activity_log", ["id", "user_id", "karma", "task_id", "peer_approved", "appraiser_approved",
                                    "updated_by", "updated_at", "created_by", "created_at", "mentor_review_status"],
             kal_rows)
    ikal_rows = []
    for u in interns:
        for _ in range(g.rng.randint(0, 6)):
            at = g.karma_time()
            ikal_rows.append((g.uid(), u["id"], g.rng.randint(1, 4) * 5, "#intern-daily-log", "daily_log",
                              SYSTEM_ID, at, SYSTEM_ID, at))
    g.insert("intern_karma_activity_log", ["id", "user_id", "karma", "hashtag", "source", "created_by",
                                           "created_at", "updated_by", "updated_at"], ikal_rows)

    # ---------------------------------------------------------------- levels and interest groups
    lvl_rows, ig_rows, ig_lvl_rows = [], [], []
    for u in people:
        if g.chance(0.95):
            lvl_rows.append((g.uid(), u["id"], g.rng.choice(levels)[0], g.rng.randint(0, 100), SYSTEM_ID, now,
                             SYSTEM_ID, g.when(300)))
        for ig in g.rng.sample(igs, g.rng.randint(0, 4)):
            ig_rows.append((g.uid(), u["id"], ig[0], SYSTEM_ID, g.when(300), "LEARNER", g.chance(0.9)))
            if g.chance(0.9):
                ig_lvl_rows.append((g.uid(), u["id"], ig[0], g.rng.choice(levels[:4])[0], SYSTEM_ID, now,
                                    SYSTEM_ID, now))
    g.insert("user_lvl_link", ["id", "user_id", "level_id", "grit", "updated_by", "updated_at", "created_by",
                               "created_at"], lvl_rows)

    # ---------------------------------------------------------------- mentors
    mentors = [u for u in people if "Mentor" in u["roles"]]
    um_rows, app_rows, grant_rows, sess_rows, sul_rows = [], [], [], [], []
    company_rows = []
    for i, org in enumerate(companies[:6]):
        company_rows.append((g.uid(), people[i + 1]["id"], org[0], org[1], "About", f"company-{i}",
                             "verified" if i < 5 else "pending", now, now))
    for m in mentors:
        tier, scope_type, scope = g.rng.choice([
            ("IG_MENTOR", "IG_MENTOR", lambda: g.rng.choice(igs)[0]),
            ("CAMPUS_MENTOR", "CAMPUS_MENTOR", lambda: g.rng.choice(colleges[:10])[0]),
            ("COMPANY_MENTOR", "COMPANY_MENTOR", lambda: g.rng.choice(companies[:6])[0]),
        ])
        scope_id = scope()
        um_rows.append((g.uid(), m["id"], SYSTEM_ID, now, SYSTEM_ID, now, tier, "verified", g.chance(0.85)))
        app = g.uid()
        app_rows.append((app, m["id"], tier, g.rng.choice(["APPROVED"] * 4 + ["PENDING"]), SYSTEM_ID, SYSTEM_ID,
                         now, now))
        grant_rows.append((g.uid(), m["id"], scope_type, scope_id, g.chance(0.9), SYSTEM_ID, now, app))
        if scope_type == "IG_MENTOR":
            ig_rows.append((g.uid(), m["id"], scope_id, SYSTEM_ID, now, "MENTOR", True))
        session_type = {"IG_MENTOR": "ig_session", "CAMPUS_MENTOR": "campus_session",
                        "COMPANY_MENTOR": "company_session"}[scope_type]
        for _ in range(g.rng.randint(0, 5)):
            s = g.uid()
            status = g.rng.choice(["COMPLETED", "COMPLETED", "SCHEDULED", "CANCELLED"])
            sess_rows.append((s, scope_id, "Session", "ONLINE", now, now + dt.timedelta(hours=1), status, SYSTEM_ID, now, SYSTEM_ID, now,
                              False, session_type))
            sul_rows.append((g.uid(), s, m["id"], "MENTOR", "INVITED", now))
    g.insert("user_ig_link", ["id", "user_id", "ig_id", "created_by", "created_at", "assignment_type", "is_active"],
             ig_rows)
    g.insert("user_ig_lvl_link", ["id", "user_id", "ig_id", "level_id", "updated_by", "updated_at", "created_by",
                                  "created_at"], ig_lvl_rows)
    g.insert("company", ["id", "company_user_id", "org_id", "name", "description", "slug", "status", "created_at",
                         "updated_at"], company_rows)
    g.insert("user_mentor", ["id", "user_id", "updated_by", "updated_at", "created_by", "created_at",
                             "mentor_tier", "status", "is_active"], um_rows)
    g.insert("mentor_application", ["id", "user_id", "mentor_tier", "status", "created_by_id", "updated_by_id",
                                    "created_at", "updated_at"], app_rows)
    g.insert("mentor_scope_grant", ["id", "mentor_id", "scope_type", "scope_id", "is_active", "granted_by",
                                    "granted_at", "application_id"], grant_rows)
    g.insert("mentorship_session", ["id", "entity_id", "title", "mode", "starts_at", "ends_at", "status",
                                    "created_by", "created_at", "updated_by", "updated_at", "is_deleted",
                                    "session_type"], sess_rows)
    g.insert("mentorship_session_user_link", ["id", "session_id", "user_id", "participant_role",
                                              "attendance_status", "created_at"], sul_rows)

    # ---------------------------------------------------------------- socials and preferences
    soc_rows, dom_rows, goal_rows = [], [], []
    for u in people:
        if g.chance(0.9):
            handles = [g.rng.choice([None, "", f"{u['muid'].split('@')[0]}-{s}"]) for s in SOCIALS]
            soc_rows.append((g.uid(), u["id"], *handles, *audit()))
        for d in g.rng.sample(["Coding", "Design", "Business", "Research", "Hardware"], g.rng.randint(0, 3)):
            dom_rows.append((g.uid(), u["id"], d, now, now))
        for e in g.rng.sample(["Job", "Startup", "Higher Studies", "Freelance"], g.rng.randint(0, 2)):
            goal_rows.append((g.uid(), u["id"], e, now, now))
    g.insert("socials", ["id", "user_id", *SOCIALS, "updated_by", "updated_at", "created_by", "created_at"],
             soc_rows)
    g.insert("user_domains", ["id", "user_id", "domain_name", "created_at", "updated_at"], dom_rows)
    g.insert("user_endgoals", ["id", "user_id", "endgoal_name", "created_at", "updated_at"], goal_rows)


TABLES = ["mentorship_session_user_link", "mentorship_session", "mentor_scope_grant", "mentor_application",
          "user_mentor", "company", "user_endgoals", "user_domains", "socials", "user_ig_lvl_link", "user_ig_link",
          "user_lvl_link", "intern_karma_activity_log", "karma_activity_log", "task_list", "events",
          "user_organization_link", "wallet", "user_settings", "user_role_link", "user", "channel", "task_type",
          "interest_group", "level", "role", "organization", "department", "district", "zone", "state", "country"]


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--seed", type=int, required=True)
    p.add_argument("--users", type=int, default=3000)
    p.add_argument("--today", type=dt.date.fromisoformat, default=dt.datetime.now(dt.timezone.utc).date(),
                   help="UTC date the data is relative to (default: today, so monthly boards have rows)")
    a = p.parse_args()
    g = Gen(a.seed, a.today)
    build(g, a.users)
    w = sys.stdout.write
    w("SET NAMES utf8mb4;\nSET FOREIGN_KEY_CHECKS=0;\nSET UNIQUE_CHECKS=0;\nSET autocommit=0;\n")
    for t in TABLES:
        w(f"DELETE FROM `{t}`;\n")
    w("\n".join(g.out))
    w("\nCOMMIT;\nSET FOREIGN_KEY_CHECKS=1;\nSET UNIQUE_CHECKS=1;\n")


if __name__ == "__main__":
    main()
