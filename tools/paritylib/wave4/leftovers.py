"""Wave 4d `lf:` the leftovers of waves 0 to 3 that still ran on Django (discovery I, bucket 4): the profile share,
rank, permute, QR, terms and preferences routes (`lf_profile`), the register lookups and checks (`lf_register`),
the task and groups spreadsheets and the W2-TSK-1 pairs (`lf_sheets`), and `bulk-claim/`, the push send and
test and the beat probe (`lf_ops`). Helpers are in `d_common`; MARK `W4D<seed>`.

`setup_lf` adds, in both copies with fixed ids: the Associate role for `assoc`, the LC Reports and Push
Notifications capabilities for `lcrep` and `pusher`, three push campaigns (draft, scheduled, sent; titles
`W4D<seed> lf ...`), a country with no state and a country with one state that has no zone (names
`W4D<seed> lf ...`). Every write checks the `lf` rows; the last removes what the seed made (`forget_lf`).
"""

from __future__ import annotations

from ..core import sql
from .d_common import (BEAT, ROOT, VERSION, WHEN, adder, admin, capability, cast, crowd, drop_cache, fixed, forget,
                       insert, mark, queue_rows, quoted, redis, role, tag, target, then)
from .lf_ops import CAMPAIGNS, campaign, ops_reads, ops_writes
from .lf_profile import TARGETS, profile_fixtures, profile_reads, profile_writes, restore, settings_of
from .lf_register import places, register_fixtures, register_reads, register_writes
from .lf_sheets import sheet_fixtures, sheet_reads, sheet_writes

ANY = lambda r: True  # noqa: E731
PRIVATE = lambda r: r[2] == "0"  # noqa: E731  (a settings row that is private)


def lf_read_fixtures(db: str, seed: int) -> dict:
    return {"admin": admin(db), **profile_fixtures(db, seed), **register_fixtures(db, seed),
            **sheet_fixtures(db, seed)}


def lf_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "lf:", ROOT, fx, seed)
    for part in (profile_reads, register_reads, sheet_reads, ops_reads):
        part(add, fx, seed)
    return reqs


def lf_write_fixtures(db: str, seed: int) -> dict:
    rows = crowd(db, seed)
    # grants go to private profiles where the seed has them: the cx directory lists public learners
    # the LC Reports holder's muid goes into a header, so it is ASCII
    users = cast(rows, {"sharer": PRIVATE, "termer": lambda r: r[3] == "0", "assoc": (PRIVATE, ANY),
                        "lcrep": (lambda r: PRIVATE(r) and r[1].isascii(), lambda r: r[1].isascii()),
                        "pusher": (PRIVATE, ANY), "plain": ANY})
    ids = [r[0] for r in rows]
    return {**users, **sheet_fixtures(db, seed), "admin": admin(db), "crowd": ids, "settings": settings_of(db, ids),
            "t_pub": target(db, seed, TARGETS["t_pub"]), "suspended": register_fixtures(db, seed)["suspended"]}


def setup_lf(args, fx: dict, seed: int) -> None:
    fx["servers"], fx["dbs"] = (args.django, args.rust), (args.dj_db, args.rs_db)
    by, m = fx["admin"][0], mark(seed)
    role(args, seed, "assoc", fx["assoc"][0], "Associate")
    capability(args, seed, "lcrep", fx["lcrep"][0], "LC Reports", by)
    capability(args, seed, "pusher", fx["pusher"][0], "Push Notifications", by)
    for key in CAMPAIGNS:
        insert(args, "push_campaign", {
            "id": campaign(seed, key), "title": f"{m} lf {key}", "body": f"{m} lf {key} body", "route": None,
            "audience": '{"type": "all"}', "status": key, "respect_quiet_hours": 1,
            "scheduled_at": f"2027-01-0{seed} 09:00:00" if key == "scheduled" else None,
            "target_count": 3 if key == "sent" else 0, "sent_count": 3 if key == "sent" else 0, "skipped_count": 0,
            "failed_count": 0, "created_by": fx["pusher"][0] if key == "draft" else by, "created_at": WHEN,
            "updated_at": WHEN, "sent_at": WHEN if key == "sent" else None})
    names = places(seed)
    for key in ("empty", "holder"):
        insert(args, "country", {"id": fixed(seed, f"country-{key}"), "name": names[key], "updated_by": by,
                                 "updated_at": WHEN, "created_by": by, "created_at": WHEN})
    insert(args, "state", {"id": fixed(seed, "state"), "name": names["state"],
                           "country_id": fixed(seed, "country-holder"), "updated_by": by, "updated_at": WHEN,
                           "created_by": by, "created_at": WHEN})


def lf_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "lf:", ROOT, fx, seed, check=("lf",))
    for part in (profile_writes, register_writes, sheet_writes, ops_writes):
        part(add, fx, seed)
    then(reqs[-1], lambda args: forget_lf(args, fx, seed))
    return reqs


def lf_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    s, fx = meta["seed"], meta["fx"]
    users, camps = quoted(fx["crowd"]), quoted([campaign(s, k) for k in CAMPAIGNS])
    rows = sql(db, f"""SELECT 'settings', u.muid, st.is_public, st.is_userterms_approved FROM user_settings st
                       JOIN user u ON u.id = st.user_id WHERE st.user_id IN ({users}) ORDER BY u.muid, st.id""")
    rows += sql(db, f"""SELECT 'task', t.hashtag, t.title, t.description, t.karma, t.usage_count, t.variable_karma,
                               l.name, c.name, ty.title, g.name, o.code, t.event, t.active, t.is_deleted, t.status,
                               t.approval_status, cu.muid, uu.muid
                        FROM task_list t LEFT JOIN level l ON l.id = t.level_id
                        LEFT JOIN channel c ON c.id = t.channel_id
                        LEFT JOIN task_type ty ON ty.id = t.type_id LEFT JOIN interest_group g ON g.id = t.ig_id
                        LEFT JOIN organization o ON o.id = t.org_id LEFT JOIN user cu ON cu.id = t.created_by
                        LEFT JOIN user uu ON uu.id = t.updated_by
                        WHERE t.hashtag LIKE '{tag(s)}%' ORDER BY t.hashtag""")
    rows += sql(db, f"""SELECT 'campaign', title, status, target_count, sent_count, skipped_count, failed_count,
                               IFNULL(sent_at, '-') FROM push_campaign WHERE id IN ({camps}) ORDER BY title""")
    rows += sql(db, f"""SELECT 'audit', a.action_type, a.entity_name, IFNULL(u.muid, '-'), CAST(a.new_data AS CHAR)
                        FROM system_action_log a JOIN user u ON u.id = a.actor_user_id
                        WHERE (a.actor_user_id IN ({users}) OR a.entity_id IN ({camps}))
                        ORDER BY a.action_type, a.entity_name, CAST(a.new_data AS CHAR)""")
    side = "dj" if db == fx.get("dbs", (db,))[0] else "rs"
    return rows + queue_rows(meta, side)


def forget_lf(args, fx: dict, seed: int) -> None:
    """Removes everything the seed's setup and requests made, from both copies (and its cache key)."""
    users, camps = quoted(fx["crowd"]), quoted([campaign(seed, k) for k in CAMPAIGNS])
    restore(args, fx["settings"])
    forget(args,
           f"DELETE FROM system_action_log WHERE actor_user_id IN ({users}) OR entity_id IN ({camps})",
           f"DELETE FROM task_list WHERE hashtag LIKE '{tag(seed)}%'",
           f"DELETE FROM push_campaign WHERE id IN ({camps})",
           f"DELETE FROM dynamic_user WHERE id IN ({quoted([fixed(seed, 'cap-lcrep'), fixed(seed, 'cap-pusher')])})",
           f"DELETE FROM user_role_link WHERE id = '{fixed(seed, 'role-assoc')}'",
           f"DELETE FROM state WHERE id = '{fixed(seed, 'state')}'",
           f"DELETE FROM country WHERE id IN ({quoted([fixed(seed, 'country-empty'), fixed(seed, 'country-holder')])})")
    drop_cache(VERSION)
    redis(1, "DEL", BEAT)
