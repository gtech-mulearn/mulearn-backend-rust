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
import sys

from seed_w1lib import campus, events, interest_groups, jobs, mentorship, people, top100
from seed_w1lib.constants import (ADDED, APP_SETTINGS, CITIES, COUPONS, DUP_COLLEGE_CODE, EVENT_TYPES,
                                  GRANT_ONLY_REASON, JOB_STATUSES, LEAD_ROLES, NEW_IG, SESSION_STATUSES, SESSION_TYPE,
                                  SHOWCASE, STATUSES, TABLES, TAGS, TOP100_PROPOSAL, TOPICS)
from seed_w1lib.context import Context
from seed_w1lib.generator import B62, SYSTEM_ID, Base, Gen, seed, sql

# The names this module has always had, now defined in tools/seed_w1lib/.
__all__ = ["ADDED", "APP_SETTINGS", "B62", "CITIES", "COUPONS", "DUP_COLLEGE_CODE", "EVENT_TYPES", "GRANT_ONLY_REASON",
           "JOB_STATUSES", "LEAD_ROLES", "NEW_IG", "SESSION_STATUSES", "SESSION_TYPE", "SHOWCASE", "STATUSES",
           "SYSTEM_ID", "TABLES", "TAGS", "TOP100_PROPOSAL", "TOPICS", "Base", "Gen", "build", "main", "seed", "sql"]


def build(g: Gen, base: Base, n_users: int) -> None:
    """Append the layer's INSERTs to g.out. Every section draws from g's one random stream, so this
    order is part of the output: keep it, and put a new section last."""
    ctx = Context(g, base, n_users)
    ctx.add_new_ig(g.uid())  # NEW_IG's id is the stream's first draw, before the role ids
    holders = people.roles(ctx)
    grant_only = people.mentor_by_grant(ctx)
    people.organization_links(ctx)
    people.coupons_and_settings(ctx)
    interest_groups.rich_interest_group(ctx, holders)
    interest_groups.images(ctx)
    interest_groups.partners(ctx)
    interest_groups.impact_projects(ctx)
    interest_groups.media_content(ctx)
    campus.colleges(ctx)
    chapters = campus.chapters(ctx, holders)
    campus.social_links(ctx)
    campus.learning_circles(ctx)
    events.build(ctx, holders, chapters)
    jobs.jobs(ctx)
    jobs.hiring(ctx)
    mentorship.sessions(ctx, grant_only)
    top100.board(ctx)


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
