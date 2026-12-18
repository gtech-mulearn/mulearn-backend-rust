"""Events: categories, the SHOWCASE events with fixed slugs and windows and their connections, one
event for every scope and status pair, random events after those, and the tasks linked to two
showcase events. The rows themselves are made by event_factory.EventFactory."""

from __future__ import annotations

import datetime as dt
import json

from .constants import SHOWCASE, STATUSES, TASK_COLS
from .context import Context
from .event_factory import EventFactory
from .generator import SYSTEM_ID

SCOPES = ["global", "campus", "ig", "campus_ig", "company"]
STATUS_WEIGHTS = [("published", 40), ("completed", 20), ("ongoing", 6), ("draft", 8), ("cancelled", 6),
                  ("pending_approval", 6), ("pending_campus_approval", 4), ("pending_mentor_approval", 4),
                  ("rejected", 6)]
SCOPE_WEIGHTS = [("global", 40), ("campus", 20), ("ig", 20), ("campus_ig", 10), ("company", 10)]
COLLAB_KINDS = ["collab_ig", "collab_campus", "collab_company", "collab_campus_ig", "co_owner"]
INVITE_WEIGHTS = [("accepted", 6), ("pending", 3), ("rejected", 1)]
CAMPUS_CODE = "CE0001"  # the college of the w1-campus event and of a collab_campus invitation


def build(ctx: Context, holders: dict[str, list[dict]], chapters: list[tuple]) -> None:
    """Every event row of the layer and the tables around them, in stream order."""
    f = EventFactory(ctx, _categories(ctx), chapters)
    ev = _showcase(ctx, f, chapters[0])
    assert [e["slug"] for e in f.events[:len(SHOWCASE)]] == SHOWCASE
    _showcase_connections(ctx, f, ev, holders, chapters[0])
    _grid_and_random(ctx, f, chapters)
    f.write()
    _event_tasks(ctx, ev)


def _categories(ctx: Context) -> list[tuple]:
    g, now = ctx.g, ctx.now
    categories = [(g.uid(), name, f"{name} events" if i % 2 else None, g.rng.choice(ctx.igs)[0], "event", SYSTEM_ID,
                   SYSTEM_ID, now, now)
                  for i, name in enumerate(["Hackathons", "Workshops", "Tech Talks", "Café Meetups", "Competitions",
                                            "Bootcamps", "Community", "Careers"])]
    g.insert("categories", ["id", "name", "description", "entity_id", "entity_type", "created_by", "updated_by",
                            "created_at", "updated_at"], categories)
    return categories


def _showcase(ctx: Context, f: EventFactory, chapter: tuple) -> dict[str, str]:
    """The SHOWCASE events, in SHOWCASE order. Returns their ids by slug."""
    now, ig, slot = ctx.now, ctx.ig, f.slot
    campus = ctx.org_by_code[CAMPUS_CODE]
    company = ctx.company_orgs[0]
    specs = [  # slug, status, scope, window, fixed columns
        ("w1-upcoming-featured", "published", "global", slot(3, 3),
         dict(organiser_type="global_ig", organiser_ig_id=ig["AI"], is_featured=True, min_karma=100,
              venue_type="online", category_id=f.categories[0][0], tags=json.dumps(["ai", "community"]),
              cover_image="events/cover/w1-featured.webp",
              registration_url="https://register.example.test/w1-upcoming-featured", user_limit=200)),
        ("w1-ongoing", "ongoing", "global", (now - dt.timedelta(days=1), now + dt.timedelta(days=2)),
         dict(organiser_type="admin", venue_type="hybrid", min_karma=None, created_by=ctx.admin)),
        ("w1-published-ongoing", "published", "global", (now - dt.timedelta(hours=2), now + dt.timedelta(hours=4)),
         dict(organiser_type="admin")),
        ("w1-published-past", "published", "global", slot(-10, 3), {}),
        ("w1-completed", "completed", "global", slot(-30, 5), {}),
        ("w1-campus", "published", "campus", slot(5),
         dict(organiser_type="campus", scope_org_id=campus, organiser_org_id=campus)),
        ("w1-ig", "published", "ig", slot(6),
         dict(organiser_type="global_ig", scope_ig_id=ig["AI"], organiser_ig_id=ig["AI"])),
        ("w1-campus-ig", "published", "campus_ig", slot(7),
         dict(organiser_type="campus_ig", scope_org_id=chapter[1], scope_ig_id=chapter[2], scope_ci_id=chapter[0],
              organiser_ig_id=chapter[2], organiser_ci_id=chapter[0])),
        ("w1-company", "published", "company", slot(8),
         dict(organiser_type="company", scope_org_id=company, organiser_org_id=company)),
        *[("w1-" + status.replace("_", "-"), status, "global", slot(9), {})
          for status in ("draft", "pending_campus_approval", "pending_approval", "pending_mentor_approval",
                         "cancelled", "rejected")],
        ("w1-deleted", "published", "global", slot(4), dict(deleted_at=now - dt.timedelta(hours=5))),
        ("w1-min-karma-zero", "published", "global", slot(4), dict(min_karma=0)),
        ("w1-maker-cluster", "published", "global", slot(12, 6),
         dict(organiser_type="global_ig", organiser_ig_id=ctx.hw_id, is_featured=True)),
        ("w1-partner", "published", "global", slot(15),
         dict(organiser_type="partner", organiser_ig_id=None, organiser_org_id=ctx.communities[0])),
    ]
    return {slug: f.event(slug, status, scope, when, **over) for slug, status, scope, when, over in specs}


def _showcase_connections(ctx: Context, f: EventFactory, ev: dict[str, str], holders: dict[str, list[dict]],
                          chapter: tuple) -> None:
    """Every kind of connection and ticket on the featured event; interested users on two events."""
    g = ctx.g
    feat = ev["w1-upcoming-featured"]
    by = f.events[0]["created_by"]
    for kind, entity, invite in [("collab_ig", ctx.ig["WEB"], "accepted"),
                                 ("collab_campus", ctx.org_by_code[CAMPUS_CODE], "pending"),
                                 ("collab_company", ctx.company_orgs[1], "rejected"),
                                 ("collab_campus_ig", chapter[0], "accepted"),
                                 ("collab_partner", ctx.communities[1], "pending"),
                                 ("co_owner", holders["Associate"][0]["id"], "accepted")]:
        f.collab(feat, kind, entity, invite, by)
    for uid_, ticket in zip(g.rng.sample(ctx.active_ids, 3), ["active", "pending", "withdrawn"]):
        f.ticket(feat, uid_, ticket)
    f.interested(feat, 5)
    f.interested(ev["w1-ongoing"], 2)


def _grid_and_random(ctx: Context, f: EventFactory, chapters: list[tuple]) -> None:
    """Events up to max(200, users / 10): first every scope with every status once, then weighted
    picks; some deleted, some with collaborators, some with interested users."""
    g, now = ctx.g, ctx.now
    grid = [(st, sc) for sc in SCOPES for st in STATUSES]  # every scope with every status, once
    entity = {"collab_ig": lambda: g.rng.choice(ctx.all_igs)[0], "collab_campus": lambda: g.rng.choice(ctx.colleges),
              "collab_company": lambda: g.rng.choice(ctx.company_orgs),
              "collab_campus_ig": lambda: g.rng.choice(chapters)[0],  # inactive chapters too
              "co_owner": lambda: g.rng.choice(ctx.active_ids)}
    for i in range(len(f.events), max(200, ctx.n_users // 10)):
        k = i - len(SHOWCASE)
        status = grid[k][0] if k < len(grid) else g.weighted(STATUS_WEIGHTS)
        scope = grid[k][1] if k < len(grid) else g.weighted(SCOPE_WEIGHTS)
        eid = f.event(f"w1-event-{i}", status, scope, deleted_at=now - dt.timedelta(days=2) if g.chance(0.03) else None)
        e = f.events[-1]
        if g.chance(0.2):
            kinds = g.rng.sample(COLLAB_KINDS, g.rng.randint(1, 3))
            for kind in kinds:
                f.collab(eid, kind, entity[kind](), g.weighted(INVITE_WEIGHTS), e["created_by"])
        if g.chance(0.3):
            f.interested(eid, g.rng.randint(1, 8))


def _event_tasks(ctx: Context, ev: dict[str, str]) -> None:
    """Three tasks on the featured event and one on the ongoing one."""
    g, now = ctx.g, ctx.now
    feat = ev["w1-upcoming-featured"]
    task_rows = []
    for k, eid in enumerate([feat, feat, feat, ev["w1-ongoing"]]):
        task_rows.append((g.uid(), f"#w1-event-task-{k}", None, f"Event task {k}", "Show up and build.", 50, None,
                          ctx.event_type_id, None, None, True, False, 0, SYSTEM_ID, now, SYSTEM_ID, now, False, eid,
                          "active", "approved"))
    g.insert("task_list", TASK_COLS, task_rows)
