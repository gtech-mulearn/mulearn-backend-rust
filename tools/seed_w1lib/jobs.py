"""Jobs and hiring: company jobs in every status with eligibility rules, and hiring posts."""

from __future__ import annotations

import datetime as dt
import json

from .constants import CITIES, JOB_STATUSES, TOPICS
from .context import Context


def jobs(ctx: Context) -> None:
    """Jobs at every company: one per JOB_STATUSES first, then an Active one already expired, then
    weighted statuses; half of them with one to three rules."""
    g, now, admin, companies = ctx.g, ctx.now, ctx.admin, ctx.companies
    rows, rules = [], []
    for n in range(max(40, ctx.n_users // 100)):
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
        rows.append((jid, company["id"], f"{g.rng.choice(['Backend', 'Frontend', 'ML', 'Design', 'QA'])} "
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
                # Every value is drawn on every pass; only the one for `rule` is kept.
                value = {"min_karma": str(g.rng.randint(1, 20) * 50), "max_karma": str(g.rng.randint(40, 100) * 100),
                         "min_level": str(g.rng.randint(1, 4)), "max_level": str(g.rng.randint(4, 7)),
                         "skill": g.uid(), "degree": "B.Tech"}[rule]
                rules.append((g.uid(), jid, rule, value, created, created))
    g.insert("company_jobs", ["id", "company_id", "title", "experience", "job_description", "location",
                              "salary_range", "job_type", "created_at", "updated_at", "status", "is_deleted",
                              "duration_value", "duration_unit", "hourly_rate", "deliverables", "stipend",
                              "certificate_provided", "total_views", "created_by", "updated_by", "approved_by",
                              "approved_at", "rejection_reason", "expires_at"], rows)
    g.insert("company_job_rules", ["id", "job_id", "rule_type", "rule_value", "created_at", "updated_at"], rules)


def hiring(ctx: Context) -> None:
    """Hiring posts with last dates around today (one today, one yesterday) and optional fields."""
    g, today, admin = ctx.g, ctx.today, ctx.admin
    rows = []
    for n in range(max(30, ctx.n_users // 100)):
        last = today + dt.timedelta(days=0 if n == 0 else -1 if n == 1 else g.rng.randint(-120, 90))
        posted = last - dt.timedelta(days=g.rng.randint(5, 60))
        at = dt.datetime.combine(posted, dt.time(9, 0))
        rows.append((g.uid(), posted if n % 7 else None, g.rng.choice(["SDE Intern", "Designer", "Data Analyst",
                                                                       "Community Manager", "DevOps Engineer"]),
                     f"Company {n % 10}", f"Hiring {n}: {g.rng.choice(TOPICS)}" if n % 5 else None,
                     g.rng.choice(CITIES + ["Remote", None]), last, f"https://apply.example.test/{n}",
                     f"https://jd.example.test/{n}" if n % 2 else None, g.rng.choice(["3 months", "6 months", None]),
                     g.rng.choice(["10k/month", "Unpaid", None]), g.rng.randint(1, 10) if n % 3 else None,
                     "More details inside." if n % 4 == 0 else None, admin, at, admin, at))
    g.insert("hiring", ["id", "posted_date", "role", "organization", "title", "location", "lastdate", "applylink",
                        "jdlink", "duration", "remuneration", "vacancies", "extracontent", "created_by_id",
                        "created_at", "updated_by_id", "updated_at"], rows)
