"""Wave 2 team cases: the announcement list, create, edit, delete, send to everyone, and the log.

Each seed's main user is given the Push Notifications capability in both copies, and three team rows
with fixed ids (`t_edit`, `t_drop`, `t_keep`), so edits and deletes name the same row on both
servers. The log is read with filters that return one row, so its order cannot differ.

The requests that leave an intended difference behind (a repeat send, a `javascript:` link, an edit
of a system row, delete-all) run last. Django's delete-all removes every announcement, Rust's only the
team ones; each seed's setup first makes Rust's copy match Django's, so later seeds start equal.
"""

from __future__ import annotations

import datetime as dt
import subprocess
import urllib.parse
import uuid

from ..core import sql

T = "/broadcast"
KIND = "Push Notifications"
TEAM_ROWS = {"t_edit": (20, None, "SYSTEM"), "t_drop": (21, "ADMIN_BROADCAST", "ADMIN"),
             "t_keep": (22, None, "SYSTEM")}
ONE_LOG = (r"\.response\.data\[\d+\]\.(id|created_at|entity_id)",)
NEW_ROW = (r"\.response\.(id|created_at)",)
_DBS: list[str] = []


def forget_grants() -> None:
    """Both servers cache capability grants under Django's version key: drop it so they reload."""
    subprocess.run(["podman", "exec", "mulearn-bench-redis", "redis-cli", "-n", "1", "DEL",
                    ":1:dynamic_access:version"], check=True, capture_output=True)


def setup_team(args, main_id: str, seed: int, hx, at, far: str) -> None:
    """Grant the capability and insert the team rows, in both copies."""
    _DBS[:] = [args.dj_db, args.rs_db]
    mirror_broadcasts()
    for db in _DBS:
        drop_orphans(db)
        sql(db, """INSERT INTO dynamic_user (id, type, user_id, updated_by, updated_at, created_by, created_at)
                   VALUES (%s, %s, %s, %s, '2026-12-01 00:00:00', %s, '2026-12-01 00:00:00')""",
            str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w2/{seed}/grant")), KIND, main_id, main_id, main_id)
        for name, (secs, kind, category) in TEAM_ROWS.items():
            sql(db, f"""INSERT INTO broadcast_notification (id, title, description, url, target_type, target_id,
                          created_by, created_at, expires_at, notif_type, category, actor_id)
                        VALUES (%s, %s, 'team row', '/t', 'global', NULL, %s, %s, %s,
                          {'NULL' if kind is None else repr(kind)}, %s, NULL)""",
                hx(seed, name), f"T {name}", main_id, at(secs), far, category)
    forget_grants()


def drop_orphans(db: str) -> None:
    """Deletes dev's announcements whose creator seed.py removed (it rewrites `user` with foreign key
    checks off). Real data cannot hold them; Django's inner join on the creator hides them from its
    list while its count keeps them, Rust's left join lists them."""
    orphan = "LEFT JOIN user u ON u.id = b.created_by WHERE u.id IS NULL"
    sql(db, f"DELETE r FROM broadcast_notification_read r JOIN broadcast_notification b ON b.id = r.broadcast_id {orphan}")
    sql(db, f"DELETE b FROM broadcast_notification b {orphan}")


def mirror_broadcasts() -> None:
    """Rust's copy loses every announcement and receipt Django's no longer has (after delete-all).

    Run in setup, not as a request's `before` hook: the harness reads the rows before that hook."""
    dj, rs = _DBS
    sql(rs, f"""DELETE r FROM {rs}.broadcast_notification_read r WHERE NOT EXISTS
                (SELECT 1 FROM {dj}.broadcast_notification_read d WHERE d.id = r.id)""")
    sql(rs, f"""DELETE b FROM {rs}.broadcast_notification b WHERE NOT EXISTS
                (SELECT 1 FROM {dj}.broadcast_notification d WHERE d.id = b.id)""")


def team_requests(add, s: int, main: list, side_token: str, hx, hy) -> None:
    """Appends the team cases through `add(name, method, path, body=None, **kw)` (path after N)."""
    rows = ("team", "team_log")
    log = f"/activity-log/?actor={urllib.parse.quote(main[1])}"
    today = dt.datetime.now(dt.timezone.utc).date().isoformat()
    add("t:list", "GET", f"{T}/list/all/", check=rows)
    add("t:list-paged", "GET", f"{T}/list/all/?page=2&page_size=3", check=rows)
    add("t:list-bad-page", "GET", f"{T}/list/all/?page=x", check=rows)
    add("t:no-access", "GET", f"{T}/list/all/", token=side_token, check=rows)
    add("t:create-invalid", "POST", f"{T}/create/", {"title": " ", "description": "d", "expires_at": "soon"},
        check=rows)
    add("t:create-missing", "POST", f"{T}/create/", {}, check=rows)
    add("t:create", "POST", f"{T}/create/", {"title": f"T new {s}", "description": "d", "url": "/x",
                                             "expires_at": "2030-01-02T10:00+05:30"}, check=rows, mask=NEW_ROW)
    add("t:create-form", "POST", f"{T}/create/", {"title": f"T form {s}", "description": "d",
                                                  "expires_at": "2030-01-03"}, form=True, check=rows, mask=NEW_ROW)
    edit = f"{T}/update/id/{hx(s, 't_edit')}/"
    add("t:update", "PATCH", edit, {"title": "T edited", "url": "https://forms.example.com/a"}, check=rows)
    add("t:log-update", "GET", f"{log}&action=NOTIF_BROADCAST_UPDATE", mask=ONE_LOG)
    add("t:update-same", "PATCH", f"{T}/update/id/{hy('t_edit')}/", {"title": "T edited"}, check=rows)
    add("t:update-null", "PATCH", edit, {"expires_at": None}, check=rows)
    add("t:update-unknown", "PATCH", f"{T}/update/id/{hx(s, 'nobody')}/", {"title": "x"}, check=rows)
    add("t:update-not-uuid", "PATCH", f"{T}/update/id/not-a-uuid/", {"title": "x"}, check=rows)
    add("t:delete", "DELETE", f"{T}/delete/id/{hx(s, 't_drop')}/", check=rows)
    add("t:delete-again", "DELETE", f"{T}/delete/id/{hx(s, 't_drop')}/", check=rows)
    add("t:delete-not-uuid", "DELETE", f"{T}/delete/id/xyz/", check=rows)
    send = {"title": f"T send {s}", "description": "d", "redirect_url": "/s", "expires_in_days": 3}
    add("t:send", "POST", "/admin/broadcast/", send, check=rows)
    add("t:send-invalid", "POST", "/admin/broadcast/", {"title": "", "description": "d", "expires_in_days": 0},
        check=rows)
    add("t:send-long-url", "POST", "/admin/broadcast/", {"title": "x", "description": "d",
                                                         "redirect_url": "/" + "a" * 150}, check=rows)
    add("t:log-delete", "GET", f"{log}&action=NOTIF_BROADCAST_DELETE", mask=ONE_LOG)
    add("t:log-send", "GET", f"{log}&action=NOTIF_BROADCAST_SEND", mask=ONE_LOG)
    add("t:log-day", "GET", f"{log}&action=NOTIF_BROADCAST_DELETE&from={today}&to={today}", mask=ONE_LOG)
    add("t:log-to-max", "GET", f"{log}&action=NOTIF_BROADCAST_DELETE&to=9999-12-31", mask=ONE_LOG)
    add("t:log-nobody", "GET", "/activity-log/?actor=no-such-muid")
    add("t:log-unknown-action", "GET", "/activity-log/?action=NOPE")
    add("t:log-bad-date", "GET", "/activity-log/?from=2026-13-01")
    # Last: each leaves an intended difference in the rows.
    add("t:send-repeat", "POST", "/admin/broadcast/", send, check=rows)
    add("t:create-javascript", "POST", f"{T}/create/", {"title": "T js", "description": "d",
                                                        "url": "javascript:alert(1)", "expires_at": "2030-01-01"},
        check=rows)
    add("t:update-system", "PATCH", f"{T}/update/id/{hx(s, 'b_campus')}/", {"title": "hijacked"}, check=rows)
    add("t:delete-all", "DELETE", f"{T}/delete/all/", check=rows)
    add("t:delete-all-again", "DELETE", f"{T}/delete/all/", check=rows)


CHECKS = {
    # The main user's announcements; a send's expiry depends on the second it ran.
    "team": """SELECT title, description, IFNULL(url, '-'), CAST(target_type AS CHAR), IFNULL(notif_type, '-'),
                      category, IFNULL(actor_id, '-'), IFNULL(CAST(context AS CHAR), '-'),
                      IF(notif_type = 'ADMIN_BROADCAST' AND title LIKE 'T send%%', '~', expires_at)
               FROM broadcast_notification WHERE created_by = %s ORDER BY 1, 2, 3""",
    # The main user's announcement log, without the ids and times each server makes.
    "team_log": """SELECT CAST(action_type AS CHAR), entity_name,
                          IF(action_type IN ('NOTIF_BROADCAST_CREATE', 'NOTIF_BROADCAST_SEND'), '~', entity_id),
                          IFNULL(remarks, '-'),
                          IFNULL(CAST(JSON_REMOVE(old_data, '$.id', '$.created_at') AS CHAR), '-'),
                          IFNULL(CAST(JSON_REMOVE(new_data, '$.id', '$.created_at') AS CHAR), '-')
                   FROM system_action_log WHERE actor_user_id = %s AND action_type LIKE 'NOTIF%%'
                   ORDER BY 1, 3, 4, 5, 6""",
}
