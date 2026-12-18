"""Mentorship sessions in every status and time bucket, with mentor and mentee participants."""

from __future__ import annotations

import datetime as dt

from .constants import SESSION_STATUSES, SESSION_TYPE
from .context import Context

SESSION_COLS = ["id", "entity_id", "title", "description", "mode", "starts_at", "ends_at", "meeting_link", "venue",
                "status", "created_by", "created_at", "updated_by", "updated_at", "approved_by", "approved_at",
                "requested_by", "max_participants", "is_deleted", "session_type"]


def sessions(ctx: Context, grant_only: dict) -> None:
    """The 'W1 showcase *' sessions (every status in the past, now and next, on an AI grant when
    there is one), two for the grant-only mentor, then sessions on random active grants."""
    g, now, admin, active_ids = ctx.g, ctx.now, ctx.admin, ctx.active_ids
    rows, participants = [], []
    by_scope = [gr for gr in ctx.grants if gr["scope_type"] == "IG_MENTOR" and gr["scope_id"] == ctx.ig["AI"]] \
        or ctx.grants

    def session(gr_mentor: str, scope_type: str, entity: str, status: str, bucket: int, title: str,
                with_mentor: bool = True) -> None:
        sid = g.uid()
        # Both random starts are drawn whatever the bucket.
        start = {0: g.at(-60, -1), 1: now - dt.timedelta(minutes=30), 2: g.at(1, 60)}[bucket]
        mode = g.rng.choice(["ONLINE", "OFFLINE", "HYBRID"])
        mentees = g.rng.sample(active_ids, g.rng.randint(0, 4))
        rows.append((sid, entity, title, "Bring questions." if g.chance(0.7) else None, mode, start,
                     start + dt.timedelta(hours=1), f"https://meet.example.test/s-{len(rows)}"
                     if mode != "OFFLINE" else None, "Room 2" if mode != "ONLINE" else None, status, gr_mentor,
                     now - dt.timedelta(days=2), gr_mentor, now,
                     admin if status in ("SCHEDULED", "COMPLETED") else None,
                     now - dt.timedelta(days=1) if status in ("SCHEDULED", "COMPLETED") else None,
                     mentees[0] if mentees and status in ("REQUESTED", "PENDING_APPROVAL") else None,
                     g.rng.choice([None, 10, 25]), g.chance(0.03), SESSION_TYPE[scope_type]))
        if with_mentor:
            participants.append((g.uid(), sid, gr_mentor, "MENTOR", "ATTENDED" if status == "COMPLETED" else "INVITED",
                                 now))
        for m in mentees:
            if m != gr_mentor:
                participants.append((g.uid(), sid, m, "MENTEE", g.rng.choice(["ATTENDED", "ABSENT"])
                                     if status == "COMPLETED" else "INVITED", now))

    showcase = by_scope[0]
    for bucket in range(3):
        for status in SESSION_STATUSES:
            session(showcase["mentor_id"], showcase["scope_type"], showcase["scope_id"], status, bucket,
                    f"W1 showcase {status.lower()} {['past', 'now', 'next'][bucket]}")
    session(grant_only["id"], "IG_MENTOR", ctx.ig["AI"], "SCHEDULED", 2, "W1 showcase grant-only upcoming")
    session(grant_only["id"], "IG_MENTOR", ctx.ig["AI"], "COMPLETED", 0, "W1 showcase grant-only past")
    for n in range(max(72, ctx.n_users // 50)):
        gr = g.rng.choice(ctx.grants)
        session(gr["mentor_id"], gr["scope_type"], gr["scope_id"], SESSION_STATUSES[n % 6], g.rng.randint(0, 2),
                f"Session {n}", with_mentor=n % 7 != 0)
    g.insert("mentorship_session", SESSION_COLS, rows)
    g.insert("mentorship_session_user_link", ["id", "session_id", "user_id", "participant_role",
                                              "attendance_status", "created_at"], participants)
