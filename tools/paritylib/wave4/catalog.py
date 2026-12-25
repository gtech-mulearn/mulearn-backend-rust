"""Wave 4a, catalogue routes (discovery G #42-#77): skill, category, channels, feature (grit meter, app versions)
and referral.

Read phase: the skill list with every paging and sort parameter (W4-CAT-9: any `sortBy`, `perPage=0` is a 500),
dropdown, detail and tasks; the category and channel lists and details; the feature reads; an empty referral list;
and the 8 method/path combinations Django routes but cannot answer (W4-CAT-1: 500, Rust 405).

`setup_catalog` adds, identically in both copies, rows marked `W4C<seed>` (not `W4A`, so the project and event
cleanups of the same seed leave them alone until the catalogue's last request): skills `free`, `task` (linked to a
marked task) and `proj` (linked to a marked project, W4-CAT-4), channels `free` and `used` (a marked task uses it,
W4-CAT-2), categories `free` and `used` (a marked event uses it, W4-CAT-5), two referral rows, two μCoins in the
`coins` learner's wallet and the `mucoin` task the μCoin invite logs against (mu_parity has none, so Django would 500
after sending the mail). The rows check (`ct`) covers all of them, the system settings and the senders' wallets and
logs. The port allows 5 referral sends an hour per user (W4-CAT-10): `sender` makes 5 Karma sends and a sixth that
Rust refuses, and the μCoin sends come from `coins` and `poor`, so the throttle never hides a wallet change.
"""

from __future__ import annotations

from ..core import sql
from .common import NEW, WHEN, adder, admin, at, both, fixed, learners, shared

D = "/api/v1/dashboard/"
SETTINGS = ("grit_meter_enabled", "app_android_latest_version", "app_android_min_version", "app_android_store_url",
            "app_ios_latest_version", "app_ios_min_version", "app_ios_store_url")
KEYS = ("s_free", "s_task", "s_proj", "ch_free", "ch_used", "cat_free", "cat_used", "t_skill", "t_chan", "p_skill",
        "psl", "tsl", "e_cat", "ref1", "ref2")
MUCOIN = shared("ct-task-mucoin")
SENDERS = ("sender", "poor", "coins")


def cmark(seed: int) -> str:
    return f"W4C{seed}"


def catalog_read_fixtures(db: str, seed: int) -> dict:
    def pick(query: str) -> str:
        rows = sql(db, query)
        return rows[(seed - 1) % len(rows)][0]
    return {"reader": learners(db, "ct", seed, 1)[0], "admin": admin(db),
            "skill": pick("SELECT id FROM skill ORDER BY id"), "channel": pick("SELECT id FROM channel ORDER BY id"),
            "category": pick("SELECT id FROM categories ORDER BY id"),
            "proj_skill": pick("SELECT skill_id FROM project_skill_link ORDER BY id")}


def catalog_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "ct:", D, fx, seed)
    nope = fixed(seed, "ct", "nope")
    for q in ("", "?perPage=5&pageIndex=2", "?perPage=3&pageIndex=9", "?search=py", "?search=PY",
              "?sortBy=code&isAsc=false", "?sortBy=-name", "?sortBy=created_by__email", "?sortBy=bogus", "?sortBy=",
              "?perPage=0", "?perPage=abc", "?pageIndex=0", "?activeOnly=true", "?isAsc=FALSE&perPage=50"):
        add(f"skill list{q}", "GET", f"skill/{q}", "reader")
    add("skill list anon", "GET", "skill/", None)
    add("skill dropdown", "GET", "skill/dropdown/", "reader")
    add("skill dropdown anon", "GET", "skill/dropdown/", None)
    for key in ("skill", "proj_skill"):
        add(f"skill detail {key}", "GET", f"skill/{fx[key]}/", "reader")
        add(f"skill tasks {key}", "GET", f"skill/{fx[key]}/tasks/", "reader")
    add("skill detail unknown", "GET", f"skill/{nope}/", "reader")
    add("skill tasks unknown", "GET", f"skill/{nope}/tasks/", "reader")
    for q in ("", "?search=tech", "?search=CAF", "?perPage=3&pageIndex=2", "?sortBy=name"):
        add(f"category list{q}", "GET", f"category/{q}", "reader")
    add("category list anon", "GET", "category/", None)
    add("category detail", "GET", f"category/{fx['category']}/", "reader")
    add("category detail unknown", "GET", f"category/{nope}/", "reader")
    for q in ("", "?search=channel-1", "?search=900000000000000002", "?perPage=2&pageIndex=2", "?sortBy=-name"):
        add(f"channels list{q}", "GET", f"channels/{q}", "reader")
    add("channels list anon", "GET", "channels/", None)
    for name in ("grit-meter", "app-version"):
        add(f"feature {name}", "GET", f"feature/{name}/", "reader")
        add(f"feature {name} anon", "GET", f"feature/{name}/", None)
    add("referral list", "GET", "referral/", "reader")
    add("referral list anon", "GET", "referral/", None)
    add("405 GET channels/<id>/", "GET", f"channels/{fx['channel']}/", "reader")
    for method, path in (("POST", f"channels/{fx['channel']}/"), ("PUT", "channels/"), ("DELETE", "channels/"),
                         ("POST", f"category/{fx['category']}/"), ("PUT", "category/"), ("PATCH", "category/"),
                         ("DELETE", "category/")):
        shown = path.replace(fx["channel"], "<id>").replace(fx["category"], "<id>")
        add(f"405 {method} {shown}", method, path, "admin", {"name": "x"})
    return reqs


def catalog_write_fixtures(db: str, seed: int) -> dict:
    people = learners(db, "ct", seed, 8)[1:]
    names = ("ref", "r1", "r2", "sender", "poor", "learner", "coins")
    fx = {**dict(zip(names, people)), "admin": admin(db), "ids": {k: fixed(seed, "ct", k) for k in KEYS}}
    fx["r1_email"] = sql(db, "SELECT email FROM user WHERE id = %s", fx["r1"][0])[0][0]
    fx["wallets"] = {u: sql(db, "SELECT coin, IFNULL(CAST(karma_last_updated_at AS CHAR), 'NULL') FROM wallet "
                                "WHERE user_id = %s", fx[u][0])[0] for u in SENDERS}
    fx["settings"] = sql(db, f"""SELECT `key`, value, CAST(created_at AS CHAR), CAST(updated_at AS CHAR)
                                 FROM system_setting WHERE `key` IN ({', '.join(f"'{k}'" for k in SETTINGS)})""")
    fx["general"] = sql(db, "SELECT id FROM task_type WHERE title = 'General'")[0][0]
    fx["python"] = sql(db, "SELECT name FROM skill WHERE code = 'PYTHON'")[0][0]
    return fx


def setup_catalog(args, fx: dict, seed: int) -> None:
    t, i, a, h = cmark(seed), fx["ids"], fx["admin"][0], f"#w4c{seed}-"
    for key, code in (("s_free", "FREE"), ("s_task", "TASK"), ("s_proj", "PROJ")):
        both(args, f"""INSERT INTO skill (id, name, code, description, icon, is_active, created_by, created_at,
                       updated_by, updated_at) VALUES (%s, %s, %s, 'parity skill', '', 1, %s, '{WHEN}', %s, '{WHEN}')""",
             i[key], f"{t} {key} skill", f"{t}{code}", a, a)
    for key, n in (("ch_free", 1), ("ch_used", 2)):
        both(args, f"""INSERT INTO channel (id, name, discord_id, created_by, created_at, updated_by, updated_at)
                       VALUES (%s, %s, %s, %s, '{WHEN}', %s, '{WHEN}')""", i[key], f"{t} {key}",
             f"13{seed}000000000000000{n}", a, a)
    both(args, f"""INSERT IGNORE INTO task_list (id, hashtag, title, karma, type_id, active, created_by, updated_by,
                   created_at, updated_at) VALUES (%s, '#w4-mucoin', 'mucoin', 0, %s, 1, %s, %s, '{WHEN}', '{WHEN}')""",
         MUCOIN, fx["general"], a, a)
    for key, channel in (("t_skill", "NULL"), ("t_chan", f"'{i['ch_used']}'")):
        both(args, f"""INSERT INTO task_list (id, hashtag, title, karma, channel_id, type_id, active, created_by,
                       updated_by, created_at, updated_at) VALUES (%s, %s, %s, 10, {channel}, %s, 1, %s, %s, '{WHEN}',
                       '{WHEN}')""", i[key], f"{h}{key}", f"{t} {key} task", fx["general"], a, a)
    both(args, f"INSERT INTO task_skill_link (id, task_id, skill_id, created_by, created_at) VALUES (%s, %s, %s, %s, "
               f"'{WHEN}')", i["tsl"], i["t_skill"], i["s_task"], a)
    both(args, f"""INSERT INTO projects (id, title, description, status, created_by, updated_by, created_at, updated_at)
                   VALUES (%s, %s, 'parity project', 'published', %s, %s, '{WHEN}', '{WHEN}')""",
         i["p_skill"], f"{t} skill project", a, a)
    both(args, f"INSERT INTO project_skill_link (id, project_id, skill_id, created_at) VALUES (%s, %s, %s, '{WHEN}')",
         i["psl"], i["p_skill"], i["s_proj"])
    for key in ("cat_free", "cat_used"):
        both(args, f"""INSERT INTO categories (id, name, description, entity_id, entity_type, created_by, updated_by,
                       created_at, updated_at) VALUES (%s, %s, 'parity category', %s, 'event', %s, %s, '{WHEN}',
                       '{WHEN}')""", i[key], f"{t} {key}", i["e_cat"], a, a)
    both(args, f"""INSERT INTO events (id, name, title, slug, description, status, start_datetime, end_datetime,
                   venue_type, venue_online_link, scope, organiser_type, event_type, event_scope, category_id,
                   created_by, updated_by, created_at, updated_at) VALUES (%s, %s, %s, %s, 'parity event', 'draft',
                   '{at(days=12)}', '{at(days=12, hours=2)}', 'online', 'https://meet.google.com/abc-defg-hij',
                   'global', 'admin', 'workshop', 'coder', %s, %s, %s, '{at(days=-1)}', '{at(days=-1)}')""",
         i["e_cat"], f"{t} cat", f"{t} category event", f"w4c{seed}-cat", i["cat_used"], a, a)
    for key, who, coin in (("ref1", "r1", 0), ("ref2", "r2", 1)):
        both(args, f"""INSERT INTO user_referral_link (id, user_id, referral_id, is_coin, created_by, updated_by,
                       created_at, updated_at) VALUES (%s, %s, %s, {coin}, %s, %s, '{WHEN}', '{WHEN}')""",
             i[key], fx[who][0], fx["ref"][0], fx[who][0], fx[who][0])
    both(args, "UPDATE wallet SET coin = 2 WHERE user_id = %s", fx["coins"][0])


def catalog_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "ct:", D, fx, seed, check=("ct",))
    t, i, nope = cmark(seed), fx["ids"], fixed(seed, "ct", "nope")
    s = "skill/"
    for name, who, body in (("", "admin", {"name": f"{t} New Skill", "code": f"w{seed}new", "description": "d",
                                           "icon": "bolt"}),
                            (" dup name", "admin", {"name": f"{t} s_free skill", "code": f"W{seed}OTHER"}),
                            (" dup code", "admin", {"name": f"{t} Other", "code": f"{t}FREE".lower()}),
                            (" no code", "admin", {"name": f"{t} No Code"}),
                            (" long name", "admin", {"name": f"{t} " + "n" * 75, "code": f"W{seed}LONG"}),
                            (" by learner", "learner", {"name": f"{t} Sneaky", "code": f"W{seed}SNEAK"})):
        add(f"w skill create{name}", "POST", f"{s}create/", who, body, mask=NEW)
    add("w skill edit", "PUT", f"{s}{i['s_free']}/", "admin",
        {"name": f"{t} s_free renamed", "code": f"w{seed}free2", "is_active": False}, mask=NEW)
    add("w skill edit dup name", "PUT", f"{s}{i['s_free']}/", "admin", {"name": fx["python"]})
    add("w skill edit unknown", "PUT", f"{s}{nope}/", "admin", {"name": f"{t} ghost"})
    add("w skill edit by learner", "PUT", f"{s}{i['s_free']}/", "learner", {"name": f"{t} hijack"})
    add("w skill dropdown", "GET", f"{s}dropdown/", "admin", mask=NEW)
    add("w skill tasks", "GET", f"{s}{i['s_task']}/tasks/", "admin", mask=NEW)
    add("w skill detail used", "GET", f"{s}{i['s_task']}/", "admin", mask=NEW)
    for name, key, who in (("used by task", "s_task", "admin"), ("used by project", "s_proj", "admin"),
                           ("by learner", "s_free", "learner"), ("", "s_free", "admin")):
        add(f"w skill delete {name}".rstrip(), "DELETE", f"{s}{i[key]}/", who)
    add("w skill delete unknown", "DELETE", f"{s}{nope}/", "admin")
    c = "category/"
    cat = {"name": f"{t} new category", "description": "new", "entity_id": i["e_cat"], "entity_type": "event"}
    for name, who, body in (("", "admin", cat), (" no entity", "admin", {"name": f"{t} no entity"}),
                            (" bad type", "admin", {**cat, "name": f"{t} bad type", "entity_type": "project"}),
                            (" by learner", "learner", {**cat, "name": f"{t} sneaky"})):
        add(f"w category create{name}", "POST", c, who, body, mask=NEW)
    add("w category put", "PUT", f"{c}{i['cat_free']}/", "admin", {**cat, "name": f"{t} cat_free put"}, mask=NEW)
    add("w category put partial", "PUT", f"{c}{i['cat_free']}/", "admin", {"description": "only this"})
    add("w category patch", "PATCH", f"{c}{i['cat_free']}/", "admin", {"description": "patched"}, mask=NEW)
    add("w category patch unknown", "PATCH", f"{c}{nope}/", "admin", {"description": "x"})
    add("w category put by learner", "PUT", f"{c}{i['cat_free']}/", "learner", cat)
    for name, key in (("used", "cat_used"), ("", "cat_free")):
        add(f"w category delete {name}".rstrip(), "DELETE", f"{c}{i[key]}/", "admin")
    add("w category delete unknown", "DELETE", f"{c}{nope}/", "admin")
    ch = "channels/"
    for name, who, body in (("", "admin", {"name": f"{t} new channel", "discord_id": f"14{seed}0000000000000009"}),
                            (" not a snowflake", "admin", {"name": f"{t} words", "discord_id": "general-chat"}),
                            (" dup name", "admin", {"name": f"{t} ch_free", "discord_id": "1400000000000000001"}),
                            (" no discord id", "admin", {"name": f"{t} no id"}),
                            (" by learner", "learner", {"name": f"{t} sneaky", "discord_id": "1400000000000000002"})):
        add(f"w channels create{name}", "POST", ch, who, body, mask=NEW)
    add("w channels edit with row id", "PUT", f"{ch}{i['ch_free']}/", "admin",
        {"name": f"{t} ch_free", "discord_id": i["ch_free"]})
    add("w channels rename", "PUT", f"{ch}{i['ch_free']}/", "admin", {"name": f"{t} ch_free renamed"})
    add("w channels edit unknown", "PUT", f"{ch}{nope}/", "admin", {"name": f"{t} ghost"})
    add("w channels edit by learner", "PUT", f"{ch}{i['ch_free']}/", "learner", {"name": f"{t} hijack"})
    for name, key in (("used", "ch_used"), ("", "ch_free")):
        add(f"w channels delete {name}".rstrip(), "DELETE", f"{ch}{i[key]}/", "admin")
    add("w channels delete unknown", "DELETE", f"{ch}{nope}/", "admin")
    add("w channels list", "GET", f"{ch}?search={t}", "admin", mask=NEW)
    g = "feature/grit-meter/"
    for name, who, body in (("off", "admin", {"enabled": False}), ("on", "admin", {"enabled": True}),
                            ("string", "admin", {"enabled": "true"}), ("empty", "admin", {}),
                            ("by learner", "learner", {"enabled": False})):
        add(f"w grit {name}", "POST", g, who, body)
    add("w grit read", "GET", g, "learner")
    v = "feature/app-version/"
    for name, who, body in (("android latest", "admin", {"android": {"latest_version": "1.4.0"}}),
                            ("ios link", "admin", {"ios": {"store_url": " https://apps.apple.com/app/id1 ",
                                                           "min_version": None}}),
                            ("bad version", "admin", {"android": {"min_version": "v1.4"}}),
                            ("min above latest", "admin", {"android": {"min_version": "9.0.0"}}),
                            ("bad link", "admin", {"ios": {"store_url": "ftp://apps.apple.com/x"}}),
                            ("unknown platform", "admin", {"web": {"latest_version": "1.0.0"}}),
                            ("unknown field", "admin", {"android": {"build": "7"}}), ("empty", "admin", {}),
                            ("by learner", "learner", {"android": {"latest_version": "9.9.9"}})):
        add(f"w app-version {name}", "POST", v, who, body)
    add("w app-version read", "GET", v, "learner")
    r = "referral/"
    add("w referral list", "GET", r, "ref")
    add("w referral list none", "GET", r, "sender")
    for name, who, body in (("karma", "sender", {"email": f"w4c{seed}-friend@example.com", "invite_type": "Karma"}),
                            ("registered", "sender", {"email": fx["r1_email"], "invite_type": "Karma"}),
                            ("unknown type", "sender", {"email": f"w4c{seed}-x@example.com", "invite_type": "Gold"}),
                            ("no email", "sender", {"invite_type": "Karma"}),
                            ("karma again", "sender", {"email": f"w4c{seed}-friend2@example.com", "invite_type": "Karma"}),
                            ("throttled", "sender", {"email": f"w4c{seed}-friend3@example.com", "invite_type": "Karma"}),
                            ("mucoin 1", "coins", {"email": f"w4c{seed}-c1@example.com", "invite_type": "Mucoin"}),
                            ("mucoin 2", "coins", {"email": f"w4c{seed}-c2@example.com", "invite_type": "Mucoin"}),
                            ("mucoin spent", "coins", {"email": f"w4c{seed}-c3@example.com", "invite_type": "Mucoin"}),
                            ("mucoin poor", "poor", {"email": f"w4c{seed}-c4@example.com", "invite_type": "Mucoin"})):
        add(f"w referral send {name}", "POST", f"{r}send-referral/", who, body)
    reqs[-1]["after"] = lambda args: forget_catalog(args, fx, seed)
    return reqs


def forget_catalog(args, fx: dict, seed: int) -> None:
    t, i, users = cmark(seed), fx["ids"], [fx[u][0] for u in SENDERS]
    marks = ", ".join(["%s"] * len(users))
    for db in (args.dj_db, args.rs_db):
        sql(db, f"DELETE FROM mucoin_activity_log WHERE user_id IN ({marks})", *users)
        sql(db, f"DELETE FROM mucoin_invite_log WHERE user_id IN ({marks})", *users)
        for u in SENDERS:
            coin, stamp = fx["wallets"][u]
            sql(db, f"UPDATE wallet SET coin = %s, karma_last_updated_at = {'NULL' if stamp == 'NULL' else '%s'} "
                    "WHERE user_id = %s", coin, *([] if stamp == "NULL" else [stamp]), fx[u][0])
        sql(db, "DELETE FROM user_referral_link WHERE id IN (%s, %s)", i["ref1"], i["ref2"])
        sql(db, f"DELETE FROM task_skill_link WHERE task_id IN (SELECT id FROM task_list WHERE hashtag LIKE '#w4c{seed}-%')")
        sql(db, f"DELETE FROM project_skill_link WHERE project_id IN (SELECT id FROM projects WHERE title LIKE '{t} %')")
        sql(db, f"DELETE FROM task_list WHERE hashtag LIKE '#w4c{seed}-%'")
        sql(db, f"DELETE FROM projects WHERE title LIKE '{t} %'")
        sql(db, f"DELETE FROM skill WHERE name LIKE '{t} %'")
        sql(db, f"DELETE FROM channel WHERE name LIKE '{t} %'")
        sql(db, f"DELETE FROM events WHERE slug LIKE 'w4c{seed}-%'")
        sql(db, f"DELETE FROM categories WHERE name LIKE '{t} %'")
        sql(db, f"DELETE FROM system_setting WHERE `key` IN ({', '.join(f"'{k}'" for k in SETTINGS)})")
        for row in fx["settings"]:
            sql(db, "INSERT INTO system_setting (`key`, value, created_at, updated_at) VALUES (%s, %s, %s, %s)", *row)


ROWS = """SELECT 'skill', s.name, CONCAT_WS('|', s.code, IFNULL(s.description, '-'), IFNULL(s.icon, '-'), s.is_active,
                 s.created_by, s.updated_by) FROM skill s WHERE s.name LIKE '{t} %'
          UNION ALL SELECT 'tsl', t.hashtag, s.name FROM task_skill_link l JOIN task_list t ON t.id = l.task_id
          JOIN skill s ON s.id = l.skill_id WHERE t.hashtag LIKE '{h}%'
          UNION ALL SELECT 'psl', p.title, s.name FROM project_skill_link l JOIN projects p ON p.id = l.project_id
          JOIN skill s ON s.id = l.skill_id WHERE p.title LIKE '{t} %'
          UNION ALL SELECT 'task', t.hashtag, IFNULL(c.name, '-') FROM task_list t LEFT JOIN channel c
          ON c.id = t.channel_id WHERE t.hashtag LIKE '{h}%'
          UNION ALL SELECT 'channel', c.name, CONCAT_WS('|', c.discord_id, c.created_by, c.updated_by) FROM channel c
          WHERE c.name LIKE '{t} %'
          UNION ALL SELECT 'category', c.name, CONCAT_WS('|', IFNULL(c.description, '-'), c.entity_id, c.entity_type,
                 c.created_by, c.updated_by) FROM categories c WHERE c.name LIKE '{t} %'
          UNION ALL SELECT 'event', e.slug, IFNULL(c.name, '-') FROM events e LEFT JOIN categories c
          ON c.id = e.category_id WHERE e.slug LIKE '{slug}%'
          UNION ALL SELECT 'setting', s.`key`, s.value FROM system_setting s WHERE s.`key` IN ({keys})
          UNION ALL SELECT 'wallet', w.user_id, CONCAT_WS('|', w.coin, w.karma) FROM wallet w WHERE w.user_id IN ({users})
          UNION ALL SELECT 'invite', l.user_id, l.email FROM mucoin_invite_log l WHERE l.user_id IN ({users})
          UNION ALL SELECT 'coin', l.user_id, CONCAT_WS('|', l.coin, l.status, l.task_id, l.created_by)
          FROM mucoin_activity_log l WHERE l.user_id IN ({users})
          ORDER BY 1, 2, 3"""


def catalog_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    seed, fx = meta["seed"], meta["fx"]
    return sql(db, ROWS.format(t=cmark(seed), h=f"#w4c{seed}-", slug=f"w4c{seed}-",
                               keys=", ".join(f"'{k}'" for k in SETTINGS),
                               users=", ".join(f"'{fx[u][0]}'" for u in SENDERS)))
