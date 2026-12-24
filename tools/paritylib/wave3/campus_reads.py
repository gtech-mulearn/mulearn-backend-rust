"""Wave 3, campus reads (`campus` home, details, stats, students: discovery B ops #1-#12, #14-#18).

Readers, all from the parity copy as it is: `lead`, a verified Campus Lead whose newest College link is
verified; `decoy`, a verified Campus Lead with no verified College link (owner default Q-B1); `learner`, a
verified member of another college (the cross-campus reads, B-Q3); the anonymous caller. `org` is the lead's college, `other` the learner's.
"""

from __future__ import annotations

from ..core import mint, sql

C = "/api/v1/dashboard/campus"
ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
LEARNER_ONLY = """NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role rr ON rr.id = rl.role_id
                  WHERE rl.user_id = u.id AND rr.title NOT IN ('Student', 'Mulearner'))"""
NEWEST_VERIFIED = """(SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                      WHERE l.user_id = u.id AND o.org_type = 'College' AND l.verified = 1
                      ORDER BY l.created_at DESC, l.id DESC LIMIT 1)"""


def campus_fixtures(db: str, seed: int) -> dict:
    leads = sql(db, f"""SELECT u.id, u.muid, {NEWEST_VERIFIED} FROM user u JOIN user_role_link rl ON rl.user_id = u.id
                        JOIN role r ON r.id = rl.role_id WHERE r.title = 'Campus Lead' AND rl.verified = 1
                        AND {ACTIVE} AND {NEWEST_VERIFIED} IS NOT NULL GROUP BY u.id, u.muid ORDER BY u.id""")
    lead = leads[(seed - 1) % len(leads)]
    decoys = sql(db, f"""SELECT u.id, u.muid FROM user u JOIN user_role_link rl ON rl.user_id = u.id
                         JOIN role r ON r.id = rl.role_id WHERE r.title = 'Campus Lead' AND rl.verified = 1
                         AND {ACTIVE} AND {NEWEST_VERIFIED} IS NULL
                         AND EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                                     WHERE l.user_id = u.id AND o.org_type = 'College')
                         GROUP BY u.id, u.muid ORDER BY u.id""")
    learner = sql(db, f"""SELECT u.id, u.muid, {NEWEST_VERIFIED} FROM user u WHERE {ACTIVE} AND {LEARNER_ONLY}
                          AND {NEWEST_VERIFIED} IS NOT NULL AND {NEWEST_VERIFIED} <> %s
                          ORDER BY u.id LIMIT 1 OFFSET {seed}""", lead[2])[0]
    student = sql(db, f"""SELECT u.muid FROM user u JOIN user_organization_link l ON l.user_id = u.id
                          WHERE l.org_id = %s AND l.verified = 1 AND {ACTIVE}
                          AND EXISTS (SELECT 1 FROM karma_activity_log k WHERE k.user_id = u.id)
                          ORDER BY u.id LIMIT 1""", lead[2])
    return {"lead": lead[:2], "org": lead[2], "decoy": decoys[(seed - 1) % len(decoys)] if decoys else None,
            "learner": learner[:2], "other": learner[2], "student": student[0][0] if student else None}


def campus_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []

    def add(name, path, who):
        user = fx[who] if who else None
        reqs.append({"name": f"c:{name}", "method": "GET", "path": f"{C}/{path}",
                     "token": mint(user[0], user[1]) if user else None,
                     "meta": {"seed": seed, "user": user[0] if user else None, "fx": fx}})

    own = ("home-summary/", "member-funnel/", "circle-health/", "recent-activity/", "recent-activity/?limit=3",
           "campus-details/", "student-level/", "weekly-karma/")
    for path in own:
        for who in ("lead", "decoy", "learner", None):
            if who == "decoy" and not fx["decoy"]:
                continue
            add(f"{path}-{who or 'anon'}", path, who)
    for q in ("", "?search=a", "?sortBy=-code", "?perPage=5&pageIndex=2"):
        add(f"campus-list{q}", f"campus-list/{q}", "learner")
    for org_key in ("org", "other"):
        for tail in ("", "karma-by-cluster/", "leaderboard/", "leaderboard/?is_alumni=false&perPage=5"):
            add(f"{org_key}/{tail}-learner", f"{fx[org_key]}/{tail}", "learner")
        add(f"student-level/{org_key}", f"student-level/{fx[org_key]}/", "learner")
        add(f"weekly-karma/{org_key}", f"weekly-karma/{fx[org_key]}/", "learner")
    add("unknown-org", "00000000-0000-4000-8000-00000000dead/", "learner")
    for q in ("", "?perPage=5", "?pageIndex=2&perPage=5", "?search=a", "?sortBy=-karma", "?sortBy=full_name",
              "?is_alumni=true", "?sortBy=rank", "?perPage=1000"):
        add(f"student-details{q}", f"student-details/{q}", "lead")
    add("student-details-learner", "student-details/", "learner")
    add("student-details-decoy", "student-details/", "decoy") if fx["decoy"] else None
    add("student-details-csv", "student-details/csv/", "lead")
    add("student-list", "student-list/", "lead")
    if fx["student"]:
        add("activity", f"students/{fx['student']}/activity/", "lead")
        add("activity-learner", f"students/{fx['student']}/activity/", "learner")
    add("activity-unknown", "students/no-such-muid@mulearn/activity/", "lead")
    return reqs
