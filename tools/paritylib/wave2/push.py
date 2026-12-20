"""Wave 2 push cases: a learner's devices and settings, and the team's push tools.

Every token a seed registers starts with `pw2s{seed}:`, so the device check reads them by prefix,
whoever holds them. Campaigns get random ids, so `cancel` acts on two campaigns setup inserts with
fixed ids in both copies (`c_cancel` scheduled, `c_sent` sent). The push settings are global: setup
clears them in both copies, and Django's cached copy, before each seed; only the Admin changes them.
Campaign `send` and `admin/test/` stay on Django until wave 5 and are not compared.

Rust keeps a stats answer for a minute per `days` (W2-NTF-16), so each seed asks for its own window;
the default and the clamped window are asked by the run's first seed only. Requests that leave an intended
difference behind run last in their group.
"""

from __future__ import annotations

import subprocess
import urllib.parse
import uuid

from ..core import mint, sql

P = "/api/v1/push"
ACTIVE = "u.suspended_at IS NULL AND u.suspended_by IS NULL"
ADMIN = f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND EXISTS (SELECT 1 FROM user_role_link rl
            JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id AND r.title = 'Admins' AND rl.verified = 1
            AND rl.is_active = 1) ORDER BY u.id LIMIT 1"""
NEW_CAMPAIGN = (r"\.response\.(id|created_at)",)
CAMPAIGN_LIST = (r"\.response\.campaigns\[\d+\]\.(id|created_at)",)
SHORT_TOKEN = "abc"
_ONCE: list[int] = []  # the seed that asks for the windows every seed would share


def tok(seed: int, tag: str) -> str:
    """An FCM-shaped token of this seed."""
    return f"pw2s{seed}:APA91b{'x' * 40}{tag}"


def campaign_id(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w2/{seed}/push/{name}"))


def forget_config() -> None:
    """Django caches the push settings under one key both servers share: drop it."""
    subprocess.run(["podman", "exec", "mulearn-bench-redis", "redis-cli", "-n", "1", "DEL",
                    ":1:push:config:v1"], check=True, capture_output=True)


def setup_push(args, w: dict, seed: int) -> None:
    """Clear the seed users' push rows and the settings; add the two campaigns and a delivery."""
    main, side = w["main"], w["side"]
    for db in (args.dj_db, args.rs_db):
        sql(db, "DELETE FROM push_config")
        for uid in (main[0], side[0]):
            for table, col in (("user_push_device", "user_id"), ("user_push_preference", "user_id"),
                               ("push_campaign", "created_by")):
                sql(db, f"DELETE FROM {table} WHERE {col} = %s", uid)
        sql(db, "DELETE FROM user_push_device WHERE token = %s OR LEFT(token, 3) = 'pw2'", SHORT_TOKEN)
        # The list is global: an earlier seed's campaign that only Django kept (W2-NTF-11) must go.
        sql(db, "DELETE FROM push_campaign WHERE LEFT(title, 2) = 'C '")
        # Distinct times: Django orders the list by created_at alone.
        for name, status, made in (("c_cancel", "scheduled", "2026-12-01 00:00:00"),
                                   ("c_sent", "sent", "2026-12-01 00:00:01")):
            sql(db, """INSERT INTO push_campaign (id, title, body, route, audience, status, scheduled_at,
                         respect_quiet_hours, target_count, created_by, created_at, updated_at)
                       VALUES (%s, %s, 'b', NULL, '{"type": "all", "ids": []}', %s, '2030-01-01 00:00:00', 1, 3,
                         %s, %s, %s)""",
                campaign_id(seed, name), f"C {name}", status, main[0], made, made)
        sql(db, """INSERT IGNORE INTO push_delivery_log (id, user_id, source, kind, variant, dedupe_key, status,
                     title, body, created_at)
                   VALUES (%s, %s, 'event', 'MEETING_SOON', 'see_you', %s, 'sent', 't', 'b',
                     UTC_TIMESTAMP(6) - INTERVAL 1 HOUR)""",
            campaign_id(seed, "delivery"), side[0], f"pw2s{seed}-k")
    forget_config()


def push_requests(add, s: int, w: dict, admin: list) -> None:
    """Appends the push cases through `add(name, method, path, body=None, **kw)` (full paths)."""
    main, side = w["main"], w["side"]
    tm, ts, ta = mint(main[0], main[1]), mint(side[0], side[1]), mint(admin[0], admin[1])
    later: list[tuple] = []

    def intended(*a, **kw):
        """Leaves an intended difference in shared rows (devices, settings): sent after every other case."""
        later.append((a, kw))

    dev = ("push_devices",)
    as_side = {"token": ts, "user": side[0], "check": dev}

    add("d:register", "POST", f"{P}/devices/", {"token": tok(s, "a"), "platform": "Android",
                                                 "app_version": "1.3.3", "timezone": "Asia/Kolkata"}, **as_side)
    add("d:register-same", "POST", f"{P}/devices/", {"token": tok(s, "a"), "platform": "android",
                                                      "app_version": "1.3.3"}, **as_side)
    add("d:register-version", "POST", f"{P}/devices/", {"token": f" {tok(s, 'a')} ", "platform": "ANDROID",
                                                         "app_version": "1.3.4-build.123456789012"}, **as_side)
    add("d:register-bad-zone", "POST", f"{P}/devices/", {"token": tok(s, "b"), "platform": "ios",
                                                          "timezone": "Mars/Base"}, **as_side)
    add("d:register-form", "POST", f"{P}/devices/", {"token": tok(s, "f"), "platform": "web"}, form=True,
        **as_side)
    add("d:register-missing", "POST", f"{P}/devices/", {}, **as_side)
    add("d:register-platform", "POST", f"{P}/devices/", {"token": tok(s, "c"), "platform": "symbian"}, **as_side)
    add("d:register-long", "POST", f"{P}/devices/", {"token": "x" * 256, "platform": "ios"}, **as_side)
    add("d:register-no-token", "POST", f"{P}/devices/", {"token": tok(s, "a")}, token=None, user=side[0],
        check=dev)
    add("d:move", "POST", f"{P}/devices/", {"token": tok(s, "b"), "platform": "ios"}, token=tm, user=main[0],
        check=dev)
    add("d:unregister", "DELETE", f"{P}/devices/", {"token": tok(s, "a")}, **as_side)
    add("d:unregister-not-mine", "DELETE", f"{P}/devices/", {"token": tok(s, "b")}, **as_side)
    add("d:unregister-query", "DELETE", f"{P}/devices/?token={urllib.parse.quote(tok(s, 'b'))}", token=tm,
        user=main[0], check=dev)
    add("d:unregister-missing", "DELETE", f"{P}/devices/", {}, **as_side)
    add("d:revive", "POST", f"{P}/devices/", {"token": tok(s, "a"), "platform": "android"}, **as_side)
    opened = {"token": ts, "user": side[0], "check": ("push_opened",)}
    add("d:opened-other", "POST", f"{P}/opened/", {"dedupe_key": f"pw2s{s}-k"}, token=tm, user=side[0],
        check=("push_opened",))
    add("d:opened", "POST", f"{P}/opened/", {"dedupe_key": f" pw2s{s}-k "}, **opened)
    add("d:opened-missing", "POST", f"{P}/opened/", {}, **opened)
    # Intended differences: token shape (W2-NTF-22), typed fields (W2-NTF-10), the device cap.
    intended("v:register-short", "POST", f"{P}/devices/", {"token": SHORT_TOKEN, "platform": "android"}, **as_side)
    intended("v:register-int", "POST", f"{P}/devices/", {"token": 5, "platform": "android"}, **as_side)
    intended("v:opened-int", "POST", f"{P}/opened/", {"dedupe_key": 5}, **opened)
    for n in range(9):
        intended(f"v:register-cap-{n}", "POST", f"{P}/devices/", {"token": tok(s, f"cap{n}"), "platform": "web"},
            **as_side)

    prefs = {"token": ts, "user": side[0], "check": ("push_prefs",)}
    add("p:get", "GET", f"{P}/preferences/", **prefs)
    add("p:patch", "PATCH", f"{P}/preferences/", {"push_enabled": False, "muted_categories": ["TASK", "KARMA", "TASK"],
                                                  "quiet_start": 21, "timezone": "Europe/London"}, **prefs)
    for name, body in (("hour", {"quiet_end": 24}), ("flag", {"push_enabled": "no"}),
                       ("muted", {"muted_categories": "TASK"}), ("muted-int", {"muted_categories": [1]}),
                       ("zone", {"timezone": "Mars/Base"}), ("zone-empty", {"timezone": ""})):
        add(f"p:patch-bad-{name}", "PATCH", f"{P}/preferences/", body, **prefs)
    add("p:get-after", "GET", f"{P}/preferences/", **prefs)
    intended("v:pref-true-hour", "PATCH", f"{P}/preferences/", {"quiet_start": True}, **prefs)
    intended("v:pref-int-zone", "PATCH", f"{P}/preferences/", {"timezone": 5}, **prefs)

    team = {"token": tm, "user": main[0], "check": ("push_config", "push_log")}
    admin_kw = {**team, "token": ta, "user": admin[0]}
    add("g:get", "GET", f"{P}/admin/config/", **team)
    add("g:get-learner", "GET", f"{P}/admin/config/", **{**team, "token": ts})
    change = {"global": {"daily_cap": 5, "kill_switch": False}, "types": {"KARMA_AWARDED": False},
              "rules": {"COMEBACK": {"enabled": False, "weight": 7}}}
    add("g:patch-not-admin", "PATCH", f"{P}/admin/config/", change, **team)
    add("g:patch", "PATCH", f"{P}/admin/config/", change, **admin_kw)
    add("g:patch-same", "PATCH", f"{P}/admin/config/", change, **admin_kw)
    for name, body in (("cap", {"global": {"daily_cap": 99}}), ("zone", {"global": {"default_timezone": "X/Y"}}),
                       ("rule", {"rules": {"NOPE": {}}}), ("weight", {"rules": {"COMEBACK": {"weight": "7"}}}),
                       ("types", {"types": {"KARMA_AWARDED": 1}}), ("global", {"global": [1]})):
        add(f"g:patch-bad-{name}", "PATCH", f"{P}/admin/config/", body, **admin_kw)
    add("g:get-after", "GET", f"{P}/admin/config/", **team)
    intended("v:config-true-int", "PATCH", f"{P}/admin/config/", {"global": {"daily_cap": True}}, **admin_kw)
    intended("v:config-type-key", "PATCH", f"{P}/admin/config/", {"types": {"NOT_A_TYPE": True}}, **admin_kw)

    camp = {"token": tm, "user": main[0], "check": ("push_campaigns", "push_log")}
    C = f"{P}/admin/campaigns/"
    add("c:list", "GET", C, mask=CAMPAIGN_LIST, **camp)
    add("c:list-learner", "GET", C, **{**camp, "token": ts})
    add("c:create", "POST", C, {"title": f" C new {s} ", "body": "b", "route": "/tasks",
                                "audience": {"type": "muids", "ids": [side[1], main[1], side[1]]}},
        mask=NEW_CAMPAIGN, **camp)
    add("c:create-scheduled", "POST", C, {"title": f"C later {s}", "body": "b", "respect_quiet_hours": False,
                                          "scheduled_at": "2030-01-02T10:00:00+05:30"}, mask=NEW_CAMPAIGN, **camp)
    add("c:create-roles", "POST", C, {"title": f"C roles {s}", "body": "b",
                                      "audience": {"type": "roles", "ids": ["Student", "Admins"]}},
        mask=NEW_CAMPAIGN, **camp)
    for name, body in (("title", {"body": "b"}), ("body", {"title": "t", "body": " "}),
                       ("route", {"title": "t", "body": "b", "route": "https://example.com"}),
                       ("audience", {"title": "t", "body": "b", "audience": {"type": "everyone"}}),
                       ("ids", {"title": "t", "body": "b", "audience": {"type": "igs", "ids": []}}),
                       ("when", {"title": "t", "body": "b", "scheduled_at": "tomorrow"}),
                       ("naive", {"title": "t", "body": "b", "scheduled_at": "2030-01-01T10:00"}),
                       ("past", {"title": "t", "body": "b", "scheduled_at": "2020-01-01T10:00Z"})):
        add(f"c:create-bad-{name}", "POST", C, body, **camp)
    add("c:list-after", "GET", C, mask=CAMPAIGN_LIST, **camp)
    add("c:cancel", "POST", f"{C}{campaign_id(s, 'c_cancel')}/cancel/", **camp)
    add("c:cancel-again", "POST", f"{C}{campaign_id(s, 'c_cancel')}/cancel/", **camp)
    add("c:cancel-sent", "POST", f"{C}{campaign_id(s, 'c_sent')}/cancel/", **camp)
    add("c:unknown-action", "POST", f"{C}{campaign_id(s, 'c_sent')}/pause/", **camp)
    add("c:unknown-campaign", "POST", f"{C}{campaign_id(s, 'nobody')}/cancel/", **camp)
    add("c:not-uuid", "POST", f"{C}xyz/cancel/", **camp)
    intended("v:campaign-quiet-text", "POST", C, {"title": f"C text {s}", "body": "b", "respect_quiet_hours": "false"},
        mask=NEW_CAMPAIGN, **camp)

    look = {"token": tm, "user": main[0], "check": ()}
    S = f"{P}/admin/stats/"
    add("s:stats", "GET", f"{S}?days={5 + s}", **look)
    add("s:learner", "GET", S, **{**look, "token": ts})
    if not _ONCE:
        _ONCE.append(s)
    if _ONCE == [s]:
        add("s:stats-default", "GET", S, **look)
        add("s:stats-clamped", "GET", f"{S}?days=500&days=", **look)
    intended("v:stats-word", "GET", f"{S}?days=week", **look)
    O = f"{P}/admin/audience-options/"
    for name, q in (("roles", "type=roles&perPage=5"), ("roles-page2", "type=roles&perPage=5&pageIndex=2"),
                    ("roles-search", "type=%20roles%20&search=adm"), ("igs", "type=igs&search=a&perPage=4"),
                    ("colleges", "type=colleges&search=college&perPage=3"),
                    ("bad-numbers", "type=igs&pageIndex=x&perPage=abc"), ("big-page", "type=igs&perPage=500"),
                    ("far-page", "type=igs&pageIndex=99999"), ("type", "type=people"), ("no-type", ""),
                    ("muids", "type=muids&perPage=5"),
                    ("muids-after", f"type=muids&perPage=3&after={urllib.parse.quote(side[1])}"),
                    ("muids-search", f"type=muids&perPage=5&search={urllib.parse.quote(side[1][:4])}")):
        add(f"o:{name}", "GET", f"{O}?{q}", **look)
    add("o:learner", "GET", f"{O}?type=roles", **{**look, "token": ts})
    for a, kw in later:
        add(*a, **kw)


def push_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    """The rows behind a push check: the seed's tokens, a user's settings or campaigns, the settings."""
    if check == "push_devices":
        return sql(db, """SELECT token, user_id, platform, IFNULL(app_version, '-'), IFNULL(timezone, '-'),
                                 is_active, failure_count FROM user_push_device
                          WHERE LEFT(token, CHAR_LENGTH(%s)) = %s OR token = %s ORDER BY token""",
                   f"pw2s{meta['seed']}:", f"pw2s{meta['seed']}:", SHORT_TOKEN)
    return sql(db, CHECKS[check], *([] if check == "push_config" else [meta["user"]]))


CHECKS = {
    "push_devices": "",
    "push_opened": """SELECT dedupe_key, IF(opened_at IS NULL, '-', 'set') FROM push_delivery_log
                      WHERE user_id = %s ORDER BY 1""",
    "push_prefs": """SELECT push_enabled, engagement_enabled, IFNULL(CAST(muted_categories AS CHAR), '-'),
                            quiet_start, quiet_end, timezone FROM user_push_preference WHERE user_id = %s""",
    "push_config": "SELECT `key`, CAST(value AS CHAR) FROM push_config ORDER BY `key`",
    "push_campaigns": """SELECT title, body, IFNULL(route, '-'), CAST(audience AS CHAR), status,
                                IFNULL(scheduled_at, '-'), respect_quiet_hours, target_count
                         FROM push_campaign WHERE created_by = %s ORDER BY 1, 6""",
    # The team's push log, without the ids each server makes.
    "push_log": """SELECT CAST(action_type AS CHAR), entity_name,
                          IF(action_type = 'PUSH_CAMPAIGN_CREATE', '~', entity_id), IFNULL(remarks, '-'),
                          IFNULL(CAST(old_data AS CHAR), '-'), IFNULL(CAST(new_data AS CHAR), '-')
                   FROM system_action_log WHERE actor_user_id = %s AND action_type LIKE 'PUSH%%'
                   ORDER BY 1, 3, 4, 5, 6""",
}
PUSH_CHECKS = tuple(CHECKS)
