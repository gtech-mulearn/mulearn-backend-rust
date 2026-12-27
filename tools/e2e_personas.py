"""Picks one account per persona on the browser runs' database and gives it a password for this run.

    python3 tools/e2e_personas.py --db mu_test_e2e_ui --out e2e/.auth/personas.json

A persona is a role the dashboard treats differently (docs/roles/README.md). For each, the account chosen holds a
verified link to that role, is not suspended, holds no Admins role and as few other roles as possible, so the run
sees what that role sees and not a mix; a seeded account (an example.test address) is preferred over a dev clone's
account, so no real person's account is named in the report. A role nobody holds cleanly (GRANTED), or a campus role nobody
holds with a verified college, is given, on the copy, to a seeded student who is a verified member of a college
with a district (the campus, zonal and district scopes come from it).
The admin persona is the dev clone's own admin, `admin@mulearn`, whose password comes from E2E_ADMIN_PASSWORD at
run time and is never written here or changed.

Every other chosen account gets a random password for this run, written as a Django PBKDF2 hash on the given
copy only (a mu_test* database; never mu_dev). The output file (mode 0600, under the gitignored e2e/.auth/)
holds the logins for the browser tests; it is a throwaway like the database.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import secrets
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from paritylib.core import DEVCLONE, django_hash  # noqa: E402

ADMIN_MUID = "admin@mulearn"
SAFE_DB = re.compile(r"^mu_test[a-z0-9_]*$")

# key, label, SQL condition on role.title (r.title), what the persona does (for the report).
PERSONAS = [
    ("learner", "Learner (Student)", "r.title = 'Student'", "earns karma, joins IGs, circles and events"),
    ("mulearner", "Learner (Mulearner, not a student)", "r.title = 'Mulearner'", "a learner outside college"),
    ("mentor", "Mentor", "r.title = 'Mentor'", "guides learners, sessions, task requests"),
    ("company", "Company", "r.title = 'Company'", "jobs, collaborations, IG sponsorship"),
    ("campus_lead", "Campus Lead", "r.title = 'Campus Lead'", "runs the campus chapter"),
    ("lead_enabler", "Lead Enabler", "r.title = 'Lead Enabler'", "faculty lead of a campus"),
    ("enabler", "Enabler", "r.title = 'Enabler'", "faculty member supporting a campus"),
    ("ig_lead", "IG Lead", "r.title LIKE '% IGLead' AND r.title NOT LIKE '%Campus%' AND r.title NOT LIKE '%Cluster%'",
     "leads one interest group"),
    ("campus_ig_lead", "Campus IG Lead", "r.title LIKE '% CampusIGLead'", "leads an IG on one campus"),
    ("zonal_lead", "Zonal Campus Lead", "r.title = 'Zonal Campus Lead'", "oversees the campuses of a zone"),
    ("district_lead", "District Campus Lead", "r.title = 'District Campus Lead'", "oversees a district's campuses"),
    ("intern", "Intern", "r.title = 'Intern'", "tasks, timesheet, leave, monthly review"),
    ("intern_lead", "Intern Lead", "r.title = 'Intern Lead'", "reviews interns' work"),
    ("associate", "Associate", "r.title = 'Associate'", "verifies roles and sessions"),
    ("fellow", "Fellow", "r.title = 'Fellow'", "verifies roles and sessions"),
    ("tech_team", "Tech Team", "r.title = 'Tech Team'", "error logs and system pages"),
    ("comic_admin", "Comic Admin", "r.title = 'Comic Admin'", "manages muComics"),
    ("appraiser", "Appraiser", "r.title = 'Appraiser'", "appraises karma claims"),
]


# Roles given for the run to a fresh seeded student: on the dev clone nobody holds them, or only accounts that
# hold many roles at once (Admins among them).
GRANTED = {"zonal_lead", "district_lead", "fellow", "tech_team", "comic_admin", "appraiser"}
# Personas whose pages read their campus: Rust (like Django) needs a verified membership of a college for them.
CAMPUS = {"campus_lead", "lead_enabler", "enabler", "campus_ig_lead"}
VERIFIED_COLLEGE = """EXISTS (SELECT 1 FROM user_organization_link m JOIN organization c ON c.id = m.org_id
                                   WHERE m.user_id = u.id AND m.verified = 1 AND c.org_type = 'College')"""


def run_sql(db: str, query: str) -> list[list[str]]:
    out = subprocess.run(["bash", str(DEVCLONE), "sql", db, "--default-character-set=utf8mb4", "-N", "-e", query],
                         check=True, capture_output=True, text=True).stdout
    return [line.split("\t") for line in out.splitlines() if line]


def candidates_query(condition: str, campus: bool = False) -> str:
    """Active holders of a verified, active, unrevoked matching role (with `campus`, also a verified member of a
    college), fewest other roles first, seeded accounts first.

    >>> "r.title = 'Mentor'" in candidates_query("r.title = 'Mentor'")
    True
    >>> "l.is_active = 1 AND l.revoked_at IS NULL" in candidates_query("x")
    True
    """
    return f"""
        SELECT u.id, u.muid, u.full_name, r.title,
               (SELECT COUNT(*) FROM user_role_link o WHERE o.user_id = u.id AND o.verified = 1) AS roles,
               u.email LIKE '%@example.test' AS seeded
        FROM user_role_link l JOIN role r ON r.id = l.role_id JOIN `user` u ON u.id = l.user_id
        WHERE l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL AND u.suspended_at IS NULL
          AND u.muid <> '{ADMIN_MUID}' AND ({condition}){f" AND {VERIFIED_COLLEGE}" if campus else ""}
          AND u.muid NOT IN ('system@mulearn', 'system-dev@mulearn', 'systemadmin@mulearn')
          AND NOT EXISTS (SELECT 1 FROM user_role_link a JOIN role ra ON ra.id = a.role_id
                          WHERE a.user_id = u.id AND a.verified = 1 AND ra.title = 'Admins')
        ORDER BY seeded DESC, roles, u.muid LIMIT 5"""


def student_query(used: set[str]) -> str:
    """Seeded students with Student as their only verified role and a verified membership of a college in a
    district, not already used.

    >>> "NOT IN ('a')" in student_query({"a"})
    True
    """
    taken = ", ".join(f"'{u}'" for u in sorted(used)) or "''"
    return f"""
        SELECT u.id, u.muid, u.full_name
        FROM `user` u JOIN user_organization_link uol ON uol.user_id = u.id
        JOIN organization o ON o.id = uol.org_id AND o.org_type = 'College' AND o.district_id IS NOT NULL
        WHERE uol.verified = 1 AND u.email LIKE '%@example.test' AND u.suspended_at IS NULL AND u.id NOT IN ({taken})
          AND (SELECT GROUP_CONCAT(r.title) FROM user_role_link l JOIN role r ON r.id = l.role_id
               WHERE l.user_id = u.id AND l.verified = 1) = 'Student'
        ORDER BY u.muid LIMIT 1"""


def grant(db: str, user_id: str, condition: str) -> str | None:
    """A verified link from the user to the role, made for this run on the copy; the role's title, or None when the
    database has no such role."""
    found = run_sql(db, f"SELECT r.title FROM role r WHERE {condition} ORDER BY r.title LIMIT 1")
    if not found:
        return None
    title = found[0][0]
    run_sql(db, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active,
                                                is_primary)
                    SELECT UUID(), '{user_id}', r.id, 1, '00000000-0000-4000-8000-000000000001', UTC_TIMESTAMP(), 1, 0
                    FROM role r WHERE r.title = '{title}'""")
    return title


def granted(db: str, persona: tuple, used: set[str]) -> dict:
    """The persona given, on the copy, to an unused seeded student (`student_query`); marked missing when there is
    no such student or no such role. Adds the student to `used`."""
    key, label, condition, does = persona
    student = run_sql(db, student_query(used))
    if not student:
        return {"key": key, "label": label, "does": does, "missing": True}
    uid, muid, name = student[0]
    title = grant(db, uid, condition)
    if title is None:
        return {"key": key, "label": label, "does": does, "missing": True, "reason": "no such role"}
    used.add(uid)
    return {"key": key, "label": label, "does": does, "user_id": uid, "muid": muid, "name": name,
            "role": title, "verified_roles": 2, "seeded": True, "granted": True}


def pick(db: str) -> list[dict]:
    """One account per persona (personas with no holder in the database are reported as missing)."""
    chosen, used = [], set()
    for key, label, condition, does in PERSONAS:
        if key in GRANTED:
            # A seeded student given the role by an earlier run of this tool is reused, so reruns add nothing.
            earlier = [r for r in run_sql(db, candidates_query(condition))
                       if r[0] not in used and r[5] == "1" and int(r[4]) <= 2]
            if earlier:
                uid, muid, name, title = earlier[0][:4]
                used.add(uid)
                chosen.append({"key": key, "label": label, "does": does, "user_id": uid, "muid": muid, "name": name,
                               "role": title, "verified_roles": int(earlier[0][4]), "seeded": True, "granted": True})
                continue
            chosen.append(granted(db, (key, label, condition, does), used))
            continue
        rows = [r for r in run_sql(db, candidates_query(condition, key in CAMPUS)) if r[0] not in used]
        if not rows:
            # A campus role nobody holds with a verified college is granted like the roles above.
            chosen.append(granted(db, (key, label, condition, does), used) if key in CAMPUS
                          else {"key": key, "label": label, "does": does, "missing": True})
            continue
        uid, muid, name, title, roles, seeded = rows[0]
        used.add(uid)
        chosen.append({"key": key, "label": label, "does": does, "user_id": uid, "muid": muid, "name": name,
                       "role": title, "verified_roles": int(roles), "seeded": seeded == "1"})
    return chosen


def set_passwords(db: str, personas: list[dict]) -> None:
    """A random password per chosen account, stored as a Django hash on the copy."""
    for p in personas:
        if p.get("missing"):
            continue
        p["password"] = secrets.token_urlsafe(18)
        hashed = django_hash(p["password"], secrets.token_hex(11))
        run_sql(db, f"UPDATE `user` SET password = '{hashed}' WHERE id = '{p['user_id']}'")


def admin(db: str) -> dict:
    row = run_sql(db, f"SELECT id, full_name FROM `user` WHERE muid = '{ADMIN_MUID}'")
    if not row:
        raise SystemExit(f"{ADMIN_MUID} is not in {db}")
    return {"key": "admin", "label": "Admin", "does": "manages users, roles, tasks, organisations and the system",
            "user_id": row[0][0], "muid": ADMIN_MUID, "name": row[0][1], "role": "Admins", "password_env": "E2E_ADMIN_PASSWORD"}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--db", default="mu_test_e2e_ui")
    ap.add_argument("--out", default=str(HERE.parent / "e2e" / ".auth" / "personas.json"))
    args = ap.parse_args()
    if not SAFE_DB.match(args.db):
        raise SystemExit(f"refusing {args.db}: passwords are set on mu_test* copies only")
    personas = [admin(args.db), *pick(args.db)]
    set_passwords(args.db, personas[1:])
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as fh:
        json.dump(personas, fh, indent=1)
    for p in personas:
        print(f"{p['key']:15} {'MISSING' if p.get('missing') else p['muid'] + ' (' + p['role'] + ')'}"
              f"{' granted' if p.get('granted') else ''}{'' if p.get('seeded', True) else ' dev account'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
