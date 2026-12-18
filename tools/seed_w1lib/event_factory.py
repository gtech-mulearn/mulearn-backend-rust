"""How one event is made, and the rows around it.

EventFactory.event() builds an event whose scope and organiser fit together and whose time window
fits its status, with the optional columns set at random. collab(), ticket() and interested() add
the event's connections and interested users; write() inserts all three tables. Each method draws
from the stream in a fixed order, so callers must call them in a fixed order too.
"""

from __future__ import annotations

import datetime as dt
import json
from collections import defaultdict

from .constants import CITIES, EVENT_TYPES, TAGS, TOPICS
from .context import Context

EVENT_COLS = ["id", "name", "description", "updated_by", "updated_at", "created_by", "created_at", "title", "slug",
              "ig_id", "mentor_review_status", "reviewed_by", "reviewed_at", "review_feedback", "cover_image",
              "banner_image", "category_id", "status", "start_datetime", "end_datetime", "registration_url",
              "registration_deadline", "min_karma", "venue_type", "venue_address", "venue_maps_url",
              "venue_online_link", "venue_platform", "scope", "scope_org_id", "scope_ig_id", "scope_ci_id",
              "event_type", "organiser_type", "organiser_ig_id", "organiser_org_id", "organiser_ci_id", "event_scope",
              "is_featured", "is_collaboration", "interest_count", "tags", "user_limit", "deleted_at", "venue_city"]
CONNECTION_COLS = ["id", "event_id", "entity_type", "entity_id", "ticket_status", "role_label", "invite_status",
                   "rejection_reason", "responded_at", "created_by", "updated_by", "created_at", "updated_at"]


class EventFactory:
    """Collects events (as dicts keyed by column), connections and interests until write()."""

    def __init__(self, ctx: Context, categories: list[tuple], chapters: list[tuple]):
        self.ctx = ctx
        self.g = ctx.g
        self.categories = categories
        self.active_chapters = [c for c in chapters if c[5]]
        self.events: list[dict] = []
        self.collabs: list[tuple] = []
        self.interests: list[tuple] = []

    def slot(self, days: float, hours: float = 2) -> tuple[dt.datetime, dt.datetime]:
        """A fixed window: starts `days` from now, lasts `hours`."""
        start = self.ctx.now + dt.timedelta(days=days)
        return start, start + dt.timedelta(hours=hours)

    def scoped(self, scope: str) -> dict:
        """scope and organiser columns that fit together."""
        g, ctx = self.g, self.ctx
        e = dict(scope=scope)
        if scope == "global":
            kind = g.weighted([("admin", 45), ("global_ig", 40), ("partner", 10), ("company", 5)])
            e["organiser_type"] = kind
            if kind == "global_ig":
                e["organiser_ig_id"] = g.rng.choice(ctx.all_igs)[0]
            elif kind == "partner":
                e["organiser_org_id"] = g.rng.choice(ctx.communities)
            elif kind == "company":
                e["organiser_org_id"] = g.rng.choice(ctx.company_orgs)
        elif scope == "campus":
            org = g.rng.choice(ctx.colleges)
            e.update(organiser_type="campus", scope_org_id=org, organiser_org_id=org)
        elif scope == "ig":
            ig_id = g.rng.choice(ctx.all_igs)[0]
            e.update(organiser_type="global_ig", scope_ig_id=ig_id, organiser_ig_id=ig_id)
        elif scope == "campus_ig":
            ch = g.rng.choice(self.active_chapters)
            e.update(organiser_type="campus_ig", scope_org_id=ch[1], scope_ig_id=ch[2], scope_ci_id=ch[0],
                     organiser_ig_id=ch[2], organiser_ci_id=ch[0])
        else:
            org = g.rng.choice(ctx.company_orgs)
            e.update(organiser_type="company", scope_org_id=org, organiser_org_id=org)
        return e

    def window(self, status: str) -> tuple[dt.datetime, dt.datetime]:
        """A start and end that fit the status (ongoing spans now, completed is past, ...)."""
        g, now = self.g, self.ctx.now
        hours = g.rng.choice([1, 2, 3, 4, 6, 8]) if g.chance(0.8) else g.rng.choice([24, 36, 48, 72])
        if status == "completed":
            start = g.at(-400, -4)
        elif status == "ongoing" or (status == "published" and g.chance(0.15)):
            start = g.at(-3, -0.1)
            return start, max(start + dt.timedelta(hours=hours), now + dt.timedelta(hours=g.rng.randint(1, 96)))
        elif status == "published":
            start = g.at(0.1, 200) if g.chance(0.8) else g.at(-60, -2)  # past "published": hidden by end >= now
        else:
            start = g.at(-200, 200)
        return start, start + dt.timedelta(hours=hours)

    def event(self, slug: str, status: str, scope: str, when=None, **over) -> str:
        """Add one event; `when` fixes its window, `over` fixes columns (with organiser_type in it,
        the organiser columns are the caller's and scoped() is not drawn). Returns its id."""
        g, ctx = self.g, self.ctx
        now = ctx.now
        eid = g.uid()
        n = len(self.events)
        start, end = when or self.window(status)
        e = dict(id=eid, slug=slug, status=status, start_datetime=start, end_datetime=end,
                 event_type=g.rng.choice(EVENT_TYPES), event_scope=g.rng.choice(["maker", "coder", "manager",
                                                                                 "creative"]),
                 venue_type=g.rng.choice(["physical", "online", "hybrid"]), is_featured=g.chance(0.08),
                 min_karma=g.rng.choice([0, 50, 100, 500, 1000]) if g.chance(0.25) else None,
                 category_id=g.rng.choice(self.categories)[0] if g.chance(0.6) else None,
                 tags=None if g.chance(0.1) else json.dumps(g.rng.sample(TAGS, g.rng.randint(0, 3))),
                 cover_image=g.weighted([(f"events/cover/w1-{n}.webp", 4), (f"https://cdn.example.test/ev/{n}.png", 2),
                                         (None, 4)]),
                 banner_image=f"events/banner/w1-{n}.webp" if g.chance(0.3) else None,
                 user_limit=g.rng.randint(5, 50) * 10 if g.chance(0.3) else 0, deleted_at=None,  # 0: no limit
                 registration_url=f"https://register.example.test/{slug}" if g.chance(0.4) else None,
                 created_by=g.rng.choice(ctx.active_ids))
        e.update(self.scoped(scope) if "organiser_type" not in over else {"scope": scope})
        e.update(over)
        topic = g.rng.choice(TOPICS)
        e["name"] = f"{topic} {n}"[:75]
        e["title"] = e.get("title") or f"{topic} — {e['event_type'].replace('_', ' ')} {n}"
        e["description"] = f"{topic}: {e['status']} {e['scope']} event." if g.chance(0.9) else None
        e["ig_id"] = e.get("scope_ig_id") or e.get("organiser_ig_id")
        if e["registration_url"] and g.chance(0.7):
            e["registration_deadline"] = e["start_datetime"] - dt.timedelta(days=g.rng.randint(0, 10))
        if e["venue_type"] in ("online", "hybrid"):
            e["venue_online_link"] = f"https://meet.example.test/{slug}"
            e["venue_platform"] = g.rng.choice(["Google Meet", "Zoom", "Discord"])
        if e["venue_type"] in ("physical", "hybrid"):
            e["venue_city"] = g.rng.choice(CITIES)
            e["venue_address"] = f"Hall {n % 9 + 1}, {e['venue_city']}"
            e["venue_maps_url"] = f"https://maps.google.com/?q={e['venue_city']}"
        e["mentor_review_status"] = "PENDING"  # the column default, which every dev event has
        if status == "rejected":
            e.update(mentor_review_status="REJECTED", reviewed_by=ctx.admin, reviewed_at=now - dt.timedelta(days=1),
                     review_feedback="Needs a clearer agenda.")
        elif status in ("published", "ongoing", "completed") and e["ig_id"] and g.chance(0.3):
            e.update(mentor_review_status="APPROVED", reviewed_by=ctx.admin, reviewed_at=e["start_datetime"]
                     - dt.timedelta(days=3))
        e["created_at"] = min(e["start_datetime"], now) - dt.timedelta(days=g.rng.randint(1, 30))
        e["updated_at"] = now
        e["updated_by"] = e["created_by"]
        self.events.append(e)
        return eid

    def collab(self, eid: str, kind: str, entity: str, invite: str, by: str) -> None:
        """A collaborator or co-owner invitation (accepted, pending or rejected)."""
        now = self.ctx.now
        self.collabs.append((self.g.uid(), eid, kind, entity, None,
                             self.g.rng.choice(["Co-host", "Venue partner", None]), invite,
                             "Not this time." if invite == "rejected" else None,
                             None if invite == "pending" else now - dt.timedelta(days=1), by, by, now, now))

    def ticket(self, eid: str, user: str, status: str) -> None:
        """A user's ticket for the event, made by that user."""
        now = self.ctx.now
        self.collabs.append((self.g.uid(), eid, "user_ticket", user, status, None, None, None, None, user, user, now,
                             now))

    def interested(self, eid: str, k: int) -> None:
        """k random active users interested in the event."""
        g, active_ids = self.g, self.ctx.active_ids
        for uid_ in g.rng.sample(active_ids, min(k, len(active_ids))):
            self.interests.append((g.uid(), eid, uid_, g.at(-30, 0)))

    def write(self) -> None:
        """Fill the derived columns (is_collaboration, interest_count) and insert the three tables."""
        counts: dict[str, int] = defaultdict(int)
        for row in self.interests:
            counts[row[1]] += 1
        collab_events = {c[1] for c in self.collabs if c[2].startswith("collab_")}
        for e in self.events:
            e["is_collaboration"] = e["id"] in collab_events
            e["interest_count"] = counts[e["id"]]
        self.g.insert("events", EVENT_COLS, [tuple(e.get(c) for c in EVENT_COLS) for e in self.events])
        self.g.insert("events_connection", CONNECTION_COLS, self.collabs)
        self.g.insert("events_interest", ["id", "event_id", "user_id", "expressed_at"], self.interests)
