"""The seed layer: SQL that plants rows meeting each job's conditions, relative to now and varied by
seed, applied unchanged to both copies (the timestamps are literals, so both copies get the same rows).

Every job gets work, and each logged difference gets a row on both sides of it: verified and
unverified Intern, Intern Lead and Admins links (W4-INT-7), WFH leave (W4-INT-20), a task waiting
for review (W4-INT-27), deadlines just inside and outside the 48 hours (W5-CEL-5), a grant with a
sibling grant and a Mentor role (W4-MEN-25), unapproved circle karma (W5-CEL-13). People are drawn
from accounts with a wallet and no intern, mentor or Admins history, so the planted rows are theirs.
"""

from __future__ import annotations

import random
import uuid
from datetime import date, datetime, timedelta

from . import db

SYSTEM = "00000000-0000-4000-8000-000000000001"
ROLES = {"Intern": "a2a7ae1f-3ac7-452c-8df8-440407295e42", "Intern Lead": "2e47dc0e-959f-4a51-8cfe-5cd12d5db79b",
         "Admins": "c9546b43-9f9d-4129-8a44-9ebe89d9bf02", "Mentor": "f0e642f4-3328-4d08-8ded-3c9691eb79fa"}
ACHIEVEMENTS = {"karma": "85a312f6-cae3-40a1-a56f-9d067f2d593c", "tasks": "2abd6c8b-67d5-409e-8af7-da55eace8be2"}
IST = timedelta(hours=5, minutes=30)

POOL = ("SELECT u.id FROM `user` u JOIN wallet w ON w.user_id = u.id WHERE w.karma >= 200 AND u.id <> '" + SYSTEM +
        "' AND u.id NOT IN (SELECT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id "
        "WHERE r.title IN ('Intern', 'Intern Lead', 'Admins', 'Mentor')) "
        "AND u.id NOT IN (SELECT user_id FROM user_intern_team_link) "
        "AND u.id NOT IN (SELECT user_id FROM mentor_application) ORDER BY u.id")
CIRCLES = ("SELECT c.id, c.ig_id, MIN(ucl.user_id), (SELECT MIN(t.id) FROM task_list t WHERE t.ig_id = c.ig_id) "
           "FROM learning_circle c JOIN user_circle_link ucl ON ucl.circle_id = c.id AND ucl.accepted = 1 "
           "WHERE EXISTS (SELECT 1 FROM task_list t WHERE t.ig_id = c.ig_id) GROUP BY c.id, c.ig_id ORDER BY c.id")


def q(v) -> str:
    """A SQL literal."""
    if v is None:
        return "NULL"
    if isinstance(v, bool):
        return "1" if v else "0"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, datetime):
        return "'" + v.strftime("%Y-%m-%d %H:%M:%S.%f") + "'"
    if isinstance(v, date):
        return "'" + v.isoformat() + "'"
    return "'" + str(v).replace("\\", "\\\\").replace("'", "''") + "'"


class Layer:
    """The statements of one seed, and the ids the report and the self-test name."""

    def __init__(self, seed: int, now: datetime):
        self.rng = random.Random(seed)
        self.seed = seed
        self.now = now.replace(microsecond=0)
        self.today = (self.now + IST).date()
        self.sql: list[str] = []
        self.named: dict[str, str] = {}
        self.people = iter(self.rng.sample([r[0] for r in db.rows(db.SOURCE, POOL)], 48))

    def id(self) -> str:
        return str(uuid.UUID(int=self.rng.getrandbits(128), version=4))

    def person(self) -> str:
        return next(self.people)

    def insert(self, table: str, **cols) -> str:
        cols.setdefault("id", self.id())
        names = ", ".join(f"`{c}`" for c in cols)
        self.sql.append(f"INSERT INTO `{table}` ({names}) VALUES ({', '.join(q(v) for v in cols.values())});")
        return cols["id"]

    def ago(self, hours: float) -> datetime:
        return self.now - timedelta(hours=hours)

    def role(self, user: str, title: str, verified: bool) -> None:
        self.insert("user_role_link", user_id=user, role_id=ROLES[title], verified=verified, created_by=SYSTEM,
                    created_at=self.ago(400), is_active=True, is_primary=False)

    def script(self) -> str:
        return "\n".join(["SET FOREIGN_KEY_CHECKS = 1;", "START TRANSACTION;", *self.sql, "COMMIT;"])


def interns(s: Layer) -> None:
    """A team with members for the daily status, tenure end and task deadline jobs."""
    team = s.insert("intern_teams", name=f"Job parity {s.seed}", code=f"JP{s.seed}{s.rng.randint(100, 999)}",
                    is_active=True, created_by=SYSTEM, created_at=s.ago(900), updated_by=SYSTEM,
                    updated_at=s.ago(900))
    t = s.today
    day = timedelta(days=1)

    def member(name, verified=True, status="ACTIVE", previous=None, end=t + 60 * day, title="Intern"):
        user = s.person()
        if verified is not None:
            s.role(user, title, verified)
        s.named[name] = user
        s.insert("user_intern_team_link", user_id=user, team_id=team, intern_status=status,
                 previous_intern_status=previous, is_current=True, join_date=t - 30 * day, end_date=end,
                 created_by=SYSTEM, created_at=s.ago(800), updated_by=SYSTEM, updated_at=s.ago(800))
        return user

    def leave(user, kind, start, end, status="APPROVED"):
        s.insert("intern_leave_request", user_id=user, team_id=team, leave_type=kind, start_date=start, end_date=end,
                 duration_days=(end - start).days + 1, reason="job parity", status=status, created_at=s.ago(300),
                 updated_at=s.ago(300), created_by=user, updated_by=user)

    leave(member("leave_sick"), "SICK", t, t + day)
    leave(member("leave_wfh"), "WFH", t, t)
    leave(member("leave_unverified", verified=False), "CASUAL", t - day, t + day)
    leave(member("back_at_risk", status="ON_LEAVE", previous="AT_RISK"), "SICK", t - 5 * day, t - day)
    member("back_active", status="ON_LEAVE")
    leave(member("on_leave_wfh", status="ON_LEAVE", previous="ACTIVE"), "WFH", t, t)
    leave(member("leave_pending"), "SICK", t, t, status="PENDING")
    member("tenure_recent", end=t - day)
    member("tenure_old", end=t - s.rng.randint(4, 9) * day)
    member("tenure_unverified", verified=False, end=t - day)
    member("tenure_inactive", status="INACTIVE", end=t - day)
    member("lead", title="Intern Lead")
    member("lead_unverified", title="Intern Lead", verified=False)
    for name, verified in (("admin", True), ("admin_unverified", False)):
        s.named[name] = s.person()
        s.role(s.named[name], "Admins", verified)
    # Every intern task in mu_parity names an assignee the fixture lacks (a foreign key off at seeding
    # time): Django's job stops at the first one with an IntegrityError, so it would compare nothing.
    # Both copies give them a real assignee; Rust leaves such rows alone (jobs/interns.rs).
    s.sql.append(f"UPDATE intern_task SET assigned_to = {q(s.named['leave_sick'])} "
                 "WHERE assigned_to NOT IN (SELECT id FROM `user`);")
    tasks = [("NOT_STARTED", 2, 0), ("WAITING_FOR_REVIEW", 3, 0), ("COMPLETED", 2, 0), ("IN_PROGRESS", 2, 1),
             ("IN_PROGRESS", 0, 0), ("ON_HOLD", 1, 0), ("OVERDUE", 4, 0)]
    for n, (status, back, verified) in enumerate(tasks):
        deadline = t - back * day
        s.named[f"task_{status.lower()}_{n}"] = s.insert(
            "intern_task", title=f"Parity task {n}", description="job parity", assigned_to=s.named["leave_sick"],
            team_id=team, category="DEV", status=status, deadline=deadline, iso_week=deadline.isocalendar()[1],
            created_by=SYSTEM, created_at=s.ago(500), updated_by=SYSTEM, updated_at=s.ago(500),
            is_verified=verified)


def mentors(s: Layer) -> None:
    """Sessions, applications and grants around now and the 48-hour line."""
    mentor, mentee = s.person(), s.person()
    sessions = [("SCHEDULED", 3, 2, 0), ("SCHEDULED", -2, -3, 0), ("SCHEDULED", 6, 5, 1),
                ("SCHEDULED", 30, 27.5, 0), ("PENDING_APPROVAL", 4, 3, 0)]
    for n, (status, start, end, deleted) in enumerate(sessions):
        session = s.insert("mentorship_session", title=f"Parity session {n}", starts_at=s.ago(start),
                           ends_at=s.ago(end), status=status, created_by=mentor, created_at=s.ago(200),
                           updated_by=mentor, updated_at=s.ago(200), is_deleted=deleted)
        for user, role in ((mentor, "MENTOR"), (mentee, "MENTEE")):
            s.insert("mentorship_session_user_link", session_id=session, user_id=user, participant_role=role,
                     created_at=s.ago(200))
    jitter = s.rng.uniform(0.5, 3)
    for n, (status, hours) in enumerate((("PENDING", 5 + jitter), ("PENDING", 49 + jitter / 3),
                                         ("PENDING", 47 - jitter / 3), ("PENDING", -24), ("APPROVED", 5))):
        user = s.person()
        s.named[f"application_{n}"] = s.insert(
            "mentor_application", user_id=user, mentor_tier=s.rng.choice(["IG_MENTOR", "CAMPUS_MENTOR"]),
            status=status, reason="job parity", nomination_expires_at=s.ago(hours), created_by_id=user,
            updated_by_id=user, created_at=s.ago(300), updated_at=s.ago(300))
    ig = db.rows(db.SOURCE, "SELECT id FROM interest_group ORDER BY id")[s.rng.randrange(5)][0]
    for n, hours in enumerate((5 + jitter, 72 + jitter, -120)):
        user = s.person()
        s.role(user, "Mentor", True)
        app = s.insert("mentor_application", user_id=user, mentor_tier="IG_MENTOR", status="APPROVED",
                       preferred_ig_ids=None, created_by_id=user, updated_by_id=SYSTEM, created_at=s.ago(900),
                       updated_at=s.ago(800), verified_by_id=SYSTEM, verified_at=s.ago(800))
        s.named[f"grant_app_{n}"] = app
        s.insert("mentor_scope_grant", mentor_id=None, scope_type="IG_MENTOR", scope_id=ig, is_active=True,
                 granted_by=SYSTEM, granted_at=s.ago(800), application_id=app, expires_at=s.ago(hours))
        s.insert("mentor_scope_grant", mentor_id=None, scope_type="CAMPUS_MENTOR", scope_id=None, is_active=True,
                 granted_by=SYSTEM, granted_at=s.ago(800), application_id=app, expires_at=None)
        s.insert("user_ig_link", user_id=user, ig_id=ig, created_by=SYSTEM, created_at=s.ago(800),
                 assignment_type="MENTOR", is_active=True, assigned_by=SYSTEM)


def companies_events_media(s: Layer) -> None:
    company = db.rows(db.SOURCE, "SELECT id FROM company ORDER BY id")[s.rng.randrange(4)][0]
    poster = s.person()
    jitter = s.rng.uniform(0.5, 3)
    jobs = [("recent", 5 + jitter, 0, poster), ("old", 72 + jitter, 0, poster), ("future", -48, 0, poster),
            ("deleted", 5, 1, poster), ("orphan", 6, 0, None), ("edge_in", 47 - jitter / 3, 0, poster),
            ("edge_out", 49 + jitter / 3, 0, poster)]
    for name, hours, deleted, author in jobs:
        s.named[f"job_{name}"] = s.insert("company_jobs", company_id=company, title=f"Parity job {name}",
                                          job_type="Remote", status="Active", is_deleted=deleted,
                                          created_by=author, created_at=s.ago(900), updated_at=s.ago(900),
                                          expires_at=s.ago(hours))
    events = [("published", 72, 24, None), ("published", 1, -5, None), ("ongoing", 30, 2, None),
              ("published", -24, -30, None), ("published", 48, 24, s.ago(10)), ("ongoing", 5, -5, None)]
    for n, (status, start, end, deleted) in enumerate(events):
        s.insert("events", title=f"Parity event {n}", name=f"Parity event {n}", status=status,
                 start_datetime=s.ago(start), end_datetime=s.ago(end), deleted_at=deleted,
                 organiser_type="admin", created_by=SYSTEM, created_at=s.ago(900), updated_by=SYSTEM,
                 updated_at=s.ago(900))
    owner = s.person()
    for n, (status, hours) in enumerate((("PENDING", 2), ("READY", 3), ("FAILED", 24), ("ATTACHED", 24),
                                         ("PENDING", -24), ("DELETING", 48))):
        key = uuid.UUID(int=s.rng.getrandbits(128)).hex
        s.insert("media_asset", id=key, upload_id=key[::-1], owner_id=owner, purpose="ig_icon",
                 storage_key=f"parity/{s.seed}/{key}.webp", status=status, expires_at=s.ago(hours),
                 created_by=owner, updated_by=owner, created_at=s.ago(300), updated_at=s.ago(300))


def logs_orgs_karma(s: Layer) -> None:
    """Push logs, alumni candidates, stale org and circle totals, karma for the bulk achievement check."""
    user = s.person()
    for n, days in enumerate([s.rng.randint(91, 300) for _ in range(s.rng.randint(3, 6))] + [89, 10]):
        s.insert("push_delivery_log", user_id=user, source="activity", kind="parity", dedupe_key=f"parity:{n}",
                 status="sent", title="Parity", body="job parity", device_count=1, created_at=s.ago(days * 24))
    colleges = [r[0] for r in db.rows(db.SOURCE, "SELECT id FROM organization WHERE org_type = 'College' ORDER BY id")]
    company = db.rows(db.SOURCE, "SELECT id FROM organization WHERE org_type = 'Company' ORDER BY id LIMIT 1")[0][0]
    year = s.now.year
    links = [("2019", 0, colleges), ("2018", None, colleges), (str(year + 5), 1, colleges), (str(year), 1, colleges),
             ("20x5", 0, colleges), ("2015", 0, [company]), (" 2019", 0, colleges), (str(year - 1), 1, colleges)]
    for grad, alumni, orgs in links:
        s.insert("user_organization_link", user_id=s.person(), org_id=s.rng.choice(orgs), graduation_year=grad,
                 verified=True, is_alumni=alumni, created_by=SYSTEM, created_at=s.ago(900))
    stale = s.rng.sample(colleges, 2)
    s.sql.append(f"UPDATE organization SET cached_total_karma = cached_total_karma + {s.rng.randint(5, 50)} "
                 f"WHERE id IN ({q(stale[0])}, {q(stale[1])});")
    for circle, _ig, member, task in s.rng.sample(db.rows(db.SOURCE, CIRCLES), 3):
        for approved in (1, 0):
            s.insert("karma_activity_log", user_id=member, karma=s.rng.randint(5, 90), task_id=task,
                     appraiser_approved=approved, updated_by=SYSTEM, updated_at=s.ago(24 * 20), created_by=SYSTEM,
                     created_at=s.ago(24 * 20))
    task = db.rows(db.SOURCE, "SELECT id FROM task_list ORDER BY id LIMIT 1")[0][0]
    required = s.rng.randint(300, 900)
    s.insert("achievement_rule", achievement_id=ACHIEVEMENTS["karma"], version=1, rule_type="milestone",
             conditions=f'{{"milestone_type": "total_karma", "required_value": {required}}}', is_active=True,
             created_by=SYSTEM, created_at=s.ago(900), updated_at=s.ago(900))
    s.insert("achievement_rule", achievement_id=ACHIEVEMENTS["tasks"], version=1, rule_type="milestone",
             conditions='{"milestone_type": "total_tasks", "required_value": 3}', is_active=True,
             created_by=SYSTEM, created_at=s.ago(900), updated_at=s.ago(900))
    for n in range(6):
        active = s.person()
        hours = s.rng.uniform(3, 24 * 5)
        s.insert("karma_activity_log", user_id=active, karma=s.rng.randint(10, 200), task_id=task,
                 appraiser_approved=1 if n < 5 else 0, updated_by=SYSTEM, updated_at=s.ago(hours),
                 created_by=SYSTEM, created_at=s.ago(hours))


def layer(seed: int, now: datetime) -> Layer:
    """Seed `seed`'s statements, as of `now` (UTC)."""
    s = Layer(seed, now)
    interns(s)
    mentors(s)
    companies_events_media(s)
    logs_orgs_karma(s)
    return s
