"""Wave 3, campus chapters, activity, social and sessions reads (`campus::{chapters, activity, social,
sessions}`: discovery B ops #34-#58, GET only), in the read phase.

Readers come from `campus_fixtures`: the seed's Campus Lead (`lead`, college `org`) and the `learner` of another
college (not staff). `ig` is the interest group most of the college's members learn in, `circle` one of its
learning circles (each only when the college has one).
"""

from __future__ import annotations

from ..core import mint, sql
from .campus_reads import C


def campus_more_fixtures(db: str, seed: int, campus: dict) -> dict:
    org = campus["org"]
    ig = sql(db, """SELECT l.ig_id FROM user_ig_link l JOIN user_organization_link m ON m.user_id = l.user_id
                    WHERE m.org_id = %s AND m.verified = 1 AND l.is_active = 1 AND l.assignment_type = 'LEARNER'
                    GROUP BY l.ig_id ORDER BY COUNT(*) DESC, l.ig_id LIMIT 1""", org)
    circle = sql(db, "SELECT id FROM learning_circle WHERE org_id = %s ORDER BY id LIMIT 1", org)
    return {"lead": campus["lead"], "learner": campus["learner"], "org": org,
            "ig": ig[0][0] if ig else None, "circle": circle[0][0] if circle else None}


def campus_more_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []

    def add(name, path, who="lead"):
        user = fx[who] if who else None
        reqs.append({"name": f"cs:{name}", "method": "GET", "path": f"{C}/{path}",
                     "token": mint(user[0], user[1]) if user else None,
                     "meta": {"seed": seed, "user": user[0] if user else None, "fx": fx}})

    for path in ("ig-chapters/", "igs/", "igs/?search=a", "igs/?sortBy=-member_count&perPage=5",
                 "learning-circles/", "learning-circles/?sortBy=-member_count", "events/", "events/?status=draft",
                 "events/?date_from=2026-13-40", "events/distribution/", "analytics/karma-trend/",
                 "analytics/karma-trend/?days=30", "analytics/karma-trend/?days=abc", "analytics/growth/",
                 "showcase/", "sessions/list/"):
        add(path, path)
    if fx["ig"]:
        add("igs/<ig>/members/", f"igs/{fx['ig']}/members/")
        add("igs/<ig>/members/?sortBy=-karma", f"igs/{fx['ig']}/members/?sortBy=-karma&perPage=5")
    if fx["circle"]:
        add("learning-circles/<circle>/members/", f"learning-circles/{fx['circle']}/members/")
    for path in ("ig-chapters/", "igs/", "analytics/growth/", "sessions/list/"):
        add(f"{path} learner", path, "learner")
    add("igs/ anon", "igs/", None)
    return reqs
