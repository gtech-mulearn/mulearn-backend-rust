"""The state every section shares: one Context per build.

It holds the layer's generator, the lookups derived from seed.py's rows (users, roles, orgs,
interest groups, companies, mentors), and the pool of fixed-fixture users. Building it draws
nothing from the random stream. What one section makes for a later one (role holders, the
grant-only mentor, chapters) is returned by that section and passed on by seed_w1.build().
"""

from __future__ import annotations

import datetime as dt
import sys
from collections import defaultdict
from typing import Callable

from .constants import NEW_IG
from .generator import SYSTEM_ID, Base, Gen


class Context:
    """seed.py's base as lookups, plus the generator and the fixture pool."""

    def __init__(self, g: Gen, base: Base, n_users: int):
        R = base.rows
        now = g.now
        self.g = g
        self.n_users = n_users
        self.now = now
        self.today: dt.date = now.date()
        self.audit = (SYSTEM_ID, now, SYSTEM_ID, now)  # updated_by, updated_at, created_by, created_at
        self.created_audit = self.audit[2:] + self.audit[:2]  # created_by, created_at, updated_by, updated_at

        # Users and their role titles.
        self.users: list[dict] = R["user"]
        role_title = {r["id"]: r["title"] for r in R["role"]}
        self.titles: dict[str, list[str]] = defaultdict(list)
        for link in R["user_role_link"]:
            self.titles[link["user_id"]].append(role_title[link["role_id"]])
        active = [u for u in self.users[1:] if u["suspended_at"] is None]
        self.active_ids = [u["id"] for u in active]
        self.admin = self.users[1]["id"]  # seed.py gives people[0] the Admins role
        self.students = [u for u in active if "Student" in self.titles[u["id"]]]

        # Interest groups: (id, name, code) and code -> id. add_new_ig() adds NEW_IG to both.
        self.igs = [(i["id"], i["name"], i["code"]) for i in R["interest_group"]]
        self.all_igs = list(self.igs)
        self.ig = {code: i for i, _, code in self.igs}
        self.hw_id = ""

        # Organizations, companies and who belongs where.
        orgs = R["organization"]
        self.org_type = {o["id"]: o["org_type"] for o in orgs}
        self.org_by_code = {o["code"]: o["id"] for o in orgs}
        self.colleges = [o["id"] for o in orgs if o["org_type"] == "College"]
        self.communities = [o["id"] for o in orgs if o["org_type"] == "Community"]
        self.companies: list[dict] = R["company"]  # 5 verified, 1 pending
        self.verified_companies = [c for c in self.companies if c["status"] == "verified"]
        self.company_orgs = [c["org_id"] for c in self.verified_companies]
        self.links: dict[str, list[dict]] = defaultdict(list)
        self.college_members: dict[str, list[str]] = defaultdict(list)
        for link in R["user_organization_link"]:
            self.links[link["user_id"]].append(link)
            if self.org_type[link["org_id"]] == "College":
                self.college_members[link["org_id"]].append(link["user_id"])

        # Tasks and mentors.
        self.event_type_id = next(t["id"] for t in R["task_type"] if t["title"] == "Event")
        mentor_um = {m["user_id"]: m for m in R["user_mentor"]}
        self.approved_mentors = [a["user_id"] for a in R["mentor_application"]
                                 if a["status"] == "APPROVED" and mentor_um[a["user_id"]]["is_active"]]
        self.grants = [gr for gr in R["mentor_scope_grant"] if gr["is_active"]]

        # Fixed fixtures come from the highest user ids with only the Student role: tests pick users
        # by ascending id at small offsets, so these rarely become someone else's fixture.
        self._pool = sorted((u for u in active[1:] if self.titles[u["id"]] == ["Student"]),
                            key=lambda u: u["id"], reverse=True)
        self.used: set[str] = set()  # ids take() has handed out

    def add_new_ig(self, ig_id: str) -> None:
        """Make NEW_IG (its row is written by interest_groups.rich_interest_group) pickable by code
        and in all_igs. Called once, right after its id is drawn."""
        self.hw_id = ig_id
        self.all_igs = self.igs + [(ig_id, NEW_IG[0], NEW_IG[1])]
        self.ig[NEW_IG[1]] = ig_id

    def take(self, pred: Callable[[dict], object] | None = None) -> dict:
        """The next unused fixture user (that pred accepts), marked as used."""
        for u in self._pool:
            if u["id"] not in self.used and (pred is None or pred(u)):
                self.used.add(u["id"])
                return u
        sys.exit("seed_w1: too few users for the fixed fixtures; use --users 300 or more")

    def only_college(self, u: dict) -> str | None:
        """The org id when u's only organization link is one verified College link, else None."""
        ls = self.links[u["id"]]
        return ls[0]["org_id"] if len(ls) == 1 and self.org_type[ls[0]["org_id"]] == "College" and ls[0]["verified"] \
            else None
