"""Wave 1 (public reads, calendars, catalog, community partners): fixtures and read requests.

Every request carries its own client address (`X-Forwarded-For`), so neither server's per-client
limits (Rust's W1-B9/B31/B32 throttles, Django's external and campus limits) shape the answers.
`public/gta-sandshore/` is left out: Django calls a fixed outside site, and parity never leaves the
machine (the route has its own tests against a local fake).
"""

from __future__ import annotations

import random
import urllib.parse

from ..core import mint, sql
from .writes import write_fixtures

A = "/api/v1"
ACTIVE = "u.suspended_at IS NULL AND u.suspended_by IS NULL"
COUPONS = ("W1-FREE-100", "W1-STUDENT")
DUP_COLLEGE_CODE = "CE0003"
ADMIN = """EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id
           AND r.title = 'Admins' AND rl.verified = 1 AND rl.is_active = 1)"""


def ids(db: str, query: str) -> list[str]:
    return [r[0] for r in sql(db, query)]


def fixtures(db: str, seed: int) -> dict:
    rnd = random.Random(1000 + seed)

    def some(query: str, n: int) -> list:
        rows = sql(db, query)
        rnd.shuffle(rows)
        return rows[:n]

    def one(query: str) -> list[str]:
        rows = sql(db, query)
        return rows[rnd.randrange(len(rows))] if rows else []

    return {
        "rnd": rnd,
        "igs": ids(db, "SELECT id FROM interest_group ORDER BY id"),
        "hw": ids(db, "SELECT id FROM interest_group WHERE code = 'HW'"),
        "colleges": some("SELECT id, code FROM organization WHERE org_type = 'College' ORDER BY id", 3),
        "companies": some("SELECT id FROM organization WHERE org_type = 'Company' ORDER BY id", 2),
        "college_rows": [r[0] for r in some("SELECT id FROM college ORDER BY id", 2)],
        "events": [r[0] for r in some("SELECT id FROM events WHERE deleted_at IS NULL ORDER BY id", 6)],
        "showcase": ids(db, "SELECT id FROM events WHERE slug LIKE 'w1-%' AND slug NOT LIKE 'w1-event-%' ORDER BY slug"),
        "public": some(f"""SELECT u.id, u.muid FROM user u JOIN user_settings s ON s.user_id = u.id
                           WHERE s.is_public = 1 AND {ACTIVE} ORDER BY u.id""", 4),
        "private": some(f"""SELECT u.id, u.muid FROM user u JOIN user_settings s ON s.user_id = u.id
                            WHERE s.is_public = 0 AND {ACTIVE} ORDER BY u.id""", 2),
        # A viewer with a verified campus link and an IG: the scoped events and calendars differ (W1-B33).
        "viewer": one(f"""SELECT u.id, u.muid FROM user u
                          JOIN user_organization_link o ON o.user_id = u.id AND o.verified = 1
                          JOIN user_ig_link g ON g.user_id = u.id WHERE {ACTIVE} GROUP BY u.id ORDER BY u.id"""),
        "admin": one(f"SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND {ADMIN} ORDER BY u.id"),
        "countries": ids(db, "SELECT id FROM country ORDER BY id"),
        "states": [r[0] for r in some("SELECT id FROM state ORDER BY id", 2)],
        "districts": [r[0] for r in some("SELECT id FROM district ORDER BY id", 2)],
        "zones": [r[0] for r in some("SELECT id FROM zone ORDER BY id", 1)],
        "partners": ids(db, "SELECT id FROM community_partner ORDER BY id"),
        # Calendar owners that have sessions: an IG, a College and a Company organisation.
        "owners": {kind: one(f"SELECT DISTINCT entity_id FROM mentorship_session WHERE session_type = '{kind}' "
                             "ORDER BY entity_id")[0] for kind in ("ig_session", "campus_session", "company_session")},
        "names": [r[0] for r in some(f"SELECT u.full_name FROM user u WHERE {ACTIVE} ORDER BY u.id", 3)],
        "writes": write_fixtures(db, seed),
    }


def token_of(row: list[str]) -> str | None:
    return mint(row[0], row[1]) if row else None


def read_requests(fx: dict, seed: int) -> list[dict]:
    rnd = fx["rnd"]
    reqs: list[dict] = []

    def add(name, path, token=None, meta=None, method="GET", **kw):
        n = len(reqs)
        reqs.append({"name": name, "method": method, "path": A + path, "token": token, "meta": meta or {},
                     "client": f"10.{seed}.{n // 250}.{n % 250 + 1}", **kw})

    viewer, admin = token_of(fx["viewer"]), token_of(fx["admin"])
    word = urllib.parse.quote(rnd.choice(fx["names"][0].split() or ["a"])[:3])

    # Site.
    add("app-version", "/app/version/")
    add("top100", "/top100/leaderboard/")
    for org_id, code in fx["colleges"]:
        add("campus", f"/public/campus-details/{urllib.parse.quote(code)}/", meta={"org": org_id})
    add("campus:dup", f"/public/campus-details/{DUP_COLLEGE_CODE}/")
    add("campus:unknown", "/public/campus-details/NOPE404/")
    for period in ("ongoing", "previous"):
        add(f"career:{period}", f"/public/career-lab/{period}/")
        add(f"career:{period}:page", f"/public/career-lab/{period}/?perPage=5&pageIndex=2&sortBy=-lastdate")
        add(f"career:{period}:filter", f"/public/career-lab/{period}/?search=e&sortBy=role")
    for uid, muid in fx["public"][:2] + fx["private"][:1]:
        add("external-user", f"/public/external/user/?muid={urllib.parse.quote(muid)}", meta={"user": uid})
    add("external-user:unknown", "/public/external/user/?muid=nobody@mulearn")
    add("external-user:missing", "/public/external/user/")
    add("global-count", "/public/global-count/")
    add("list-ig", "/public/list-ig/")
    add("ig-list", "/public/ig/list/")
    for ig in fx["hw"] + rnd.sample(fx["igs"], 2):
        add("ig-detail", f"/public/ig/{ig}/", meta={"ig": ig})
    add("ig-detail:unknown", "/public/ig/nope/")
    add("jobs", "/public/jobs/")
    add("jobs:page", "/public/jobs/?perPage=5&pageIndex=2&sortBy=-created_at")
    add("jobs:search", f"/public/jobs/?search={word}&sortBy=title")
    add("jobs:viewer", "/public/jobs/", token=viewer)
    add("beken-top100", "/public/leaderboard/top-100/")
    add("ig-top100", "/public/list-ig-top100/")
    add("ig-top100:names", "/public/list-ig-top100/?ig_name=Hardware%20Hacking&ig_name=Web%20Development")
    add("levels", "/public/list/levels/")
    for _uid, muid in fx["public"][:2]:
        add("profile-pic", f"/public/profile-pic/{urllib.parse.quote(muid)}/")
    add("profile-pic:unknown", "/public/profile-pic/nobody@mulearn/")
    add("coupon", "/dashboard/coupon/verify-coupon/", method="POST", body={"coupon_code": COUPONS[seed % 2]})
    add("coupon:unknown", "/dashboard/coupon/verify-coupon/", method="POST", body={"coupon_code": f"NOPE{seed}"})
    add("coupon:missing", "/dashboard/coupon/verify-coupon/", method="POST", body={})

    # Events.
    E = "/public/events/"
    for q in ("", "status=upcoming", "status=ongoing,upcoming", "sortBy=-start_datetime", "sortBy=created_at",
              "sortBy=interest_count", "is_featured=true", "tags=ai", "search=cafe", "scope=global",
              "start_date=2026-12-01&end_date=2027-01-31", "start_date=2026-02-30", "perPage=5&pageIndex=2",
              f"ig_id={rnd.choice(fx['igs'])}", "event_type=workshop"):
        add(f"events?{q}", f"{E}?{q}" if q else E, meta={"query": q})
    add("events:viewer", E, token=viewer, meta={"viewer": fx["viewer"]})
    add("events-featured", f"{E}featured/")
    add("events-featured:viewer", f"{E}featured/", token=viewer, meta={"viewer": fx["viewer"]})
    for ev in fx["showcase"] + fx["events"][:3]:
        add("event", f"{E}{ev}/", meta={"event": ev})
        add("event:viewer", f"{E}{ev}/", token=viewer, meta={"event": ev, "viewer": fx["viewer"]})
    add("event:unknown", f"{E}nope/")

    # Calendars: sessions and events of one IG, College and Company, then every event and the dashboard's.
    C = "/calendar"
    month = "2026-12"
    owners = fx["owners"]
    for sessions, events, oid in (("ig-mentor", "ig", owners["ig_session"]),
                                  ("campus-mentor", "campus", owners["campus_session"]),
                                  ("company", "company", owners["company_session"])):
        for q in ("", f"month={month}", "month=2027-1", "month=2026-13", "status=scheduled", "status=COMPLETED", "month="):
            add(f"cal-sessions:{sessions}?{q}", f"{C}/{sessions}/{oid}/sessions/" + (f"?{q}" if q else ""),
                meta={"owner": oid, "kind": sessions, "query": q})
        for q in ("", f"month={month}", "status=completed", "status=upcoming", "month=x"):
            add(f"cal-events:{events}?{q}", f"{C}/{events}/{oid}/events/" + (f"?{q}" if q else ""),
                meta={"owner": oid, "kind": events, "query": q})
        add(f"cal-sessions:{sessions}:unknown", f"{C}/{sessions}/nope/sessions/")
        add(f"cal-events:{events}:unknown", f"{C}/{events}/nope/events/")
        add(f"cal-events:{events}:unknown-bad-month", f"{C}/{events}/nope/events/?month=x")
    for q in ("", f"month={month}", "scope=campus", "scope=GLOBAL", "status=ongoing", "status=past"):
        add(f"cal-events:all?{q}", f"{C}/events/" + (f"?{q}" if q else ""), meta={"query": q})
    add("cal-events:all:viewer", f"{C}/events/?month={month}", token=viewer, meta={"viewer": fx["viewer"]})
    D = "/dashboard/calendar/events/"
    for q in ("month=december&year=2026", "month=Jan&year=2027", "month=feb", "month=nope",
              "start_date=2026-12-01&end_date=2026-12-31", "start_date=2026-01-01&end_date=2026-06-30",
              "start_date=2026-12-01", "", "month=december&year=2026&status=upcoming"):
        add(f"dash-calendar?{q}", D + (f"?{q}" if q else ""), token=viewer, meta={"viewer": fx["viewer"], "query": q})
    add("dash-calendar:admin", f"{D}?month=december&year=2026", token=admin, meta={"viewer": fx["admin"]})
    add("dash-calendar:no-token", f"{D}?month=december&year=2026")
    add("dash-calendar:bad-token", f"{D}?month=december&year=2026", token="bad")

    # Catalog lists.
    L = "/dashboard/location"
    for level in ("countries", "states", "zones"):
        add(f"dropdown:{level}", f"{L}/{level}/list/")
    P = "/public/list"
    add("public-countries", f"{P}/country/")
    add("public-states", f"{P}/state/?country_id={fx['countries'][0]}")
    for st in fx["states"]:
        add("public-districts", f"{P}/district/?state_id={st}")
    for d in fx["districts"]:
        add("public-colleges", f"{P}/college/?district_id={d}")
    add("public-states:missing", f"{P}/state/")
    add("public-colleges:missing", f"{P}/college/")
    K = "/dashboard/college"
    for q in ("", "sortBy=org", "sortBy=-org", "search=college", "perPage=5&pageIndex=2"):
        add(f"colleges?{q.split('=')[0]}", f"{K}/" + (f"?{q}" if q else ""), meta={"query": q})
    for row in fx["college_rows"]:
        add("college", f"{K}/{row}/")
    add("college:unknown", f"{K}/nope/")

    # Location admin pages (Admins).
    for level, some_id in (("countries", fx["countries"][0]), ("states", fx["states"][0]),
                           ("zones", fx["zones"][0]), ("districts", fx["districts"][0])):
        add(f"locations:{level}", f"{L}/{level}/", token=admin)
        add(f"locations:{level}:sorted", f"{L}/{level}/?sortBy=-label&perPage=5", token=admin)
        add(f"locations:{level}:search", f"{L}/{level}/?search=a", token=admin)
        add(f"locations:{level}:one", f"{L}/{level}/{some_id}/", token=admin)
        add(f"locations:{level}:unknown", f"{L}/{level}/nope/", token=admin)
        add(f"locations:{level}:not-admin", f"{L}/{level}/", token=viewer)

    # Community partners (public reads).
    CP = "/dashboard/community-partner/"
    for q in ("", "sortBy=-name", "sortBy=created_at", "search=cafe", f"ig_id={rnd.choice(fx['igs'])}"):
        add(f"partners?{q.split('=')[0]}", CP + (f"?{q}" if q else ""), meta={"query": q})
    for p in fx["partners"][:2]:
        add("partner", f"{CP}{p}/")
    add("partner:unknown", f"{CP}nope/")
    return reqs
