"""The TOP100 board (top100/leaderboard): two TOP100 tasks and the karma rows of its participants.

It runs last, so adding it changed no id made before it. A participant counts only with an
approved proposal. Participants 0 and 1 tie on karma and time (the id decides); every sixth has no
proposal; one proposal is unapproved; one participant is suspended.
"""

from __future__ import annotations

from .constants import TASK_COLS, TOP100_PROPOSAL
from .context import Context
from .generator import SYSTEM_ID


def board(ctx: Context) -> None:
    g, audit, event_type_id = ctx.g, ctx.audit, ctx.event_type_id
    proposal, build_task = g.uid(), g.uid()
    g.insert("task_list", TASK_COLS + ["event"],
             [(proposal, TOP100_PROPOSAL, None, "TOP100 problem proposal", None, 200, None, event_type_id, None,
               None, True, False, 0, *audit, False, None, "active", "approved", "TOP100"),
              (build_task, "#thc-build", None, "TOP100 build", None, 100, None, event_type_id, None, None, True,
               False, 0, *audit, False, None, "active", "approved", "TOP100")])
    suspended = [u for u in ctx.users[1:] if u["suspended_at"] is not None]
    people = g.rng.sample(ctx.active_ids, 23) + [suspended[0]["id"]] if suspended else g.rng.sample(ctx.active_ids, 24)
    rows = []
    tie_time = g.at(-20, -1)
    for n, uid_ in enumerate(people):
        times = [tie_time] * 3 if n < 2 else [g.at(-60, -1) for _ in range(3)]
        if n % 6 != 5:
            rows.append((g.uid(), uid_, 200, proposal, True, n != 7, SYSTEM_ID, times[0], SYSTEM_ID, times[0],
                         "PENDING"))
        for k in range(1 if n < 2 else n % 4):
            rows.append((g.uid(), uid_, 100, build_task, True, True, SYSTEM_ID, times[1 + k % 2], SYSTEM_ID,
                         times[1 + k % 2], "PENDING"))
        rows.append((g.uid(), uid_, 100, build_task, True, False, SYSTEM_ID, times[2], SYSTEM_ID, times[2],
                     "PENDING"))  # never approved: not counted
    g.insert("karma_activity_log", ["id", "user_id", "karma", "task_id", "peer_approved", "appraiser_approved",
                                    "updated_by", "updated_at", "created_by", "created_at", "mentor_review_status"],
             rows)
