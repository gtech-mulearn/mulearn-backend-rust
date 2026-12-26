"""Wave 5b media, upload grants (`mu:`): `POST /api/v1/media/uploads/` on both servers.

Users: the first Admin (`adm`) asks for IG images; `l1`, a learner, may not; `q` and `r` hold a verified IG Lead
role (added by the setup) and unfinished uploads: `q` 19 unexpired `READY` ones, `r` 19 unexpired and 5 expired
`PENDING` ones (the quota, W5-MDA-5); `own` asks for its own `user_cover` (ADR 0015). Each answer's grants compare
through `m_common.grant_view`.

Rows (`mu`): the media rows of the area's users (`m_common.asset_rows`). The last request removes what the seed's
requests and setup made, from both copies.
"""

from __future__ import annotations

from datetime import datetime, timedelta, timezone

from ..core import sql
from .m_common import WHEN, adder, admin, asset, asset_rows, both, drop_assets, fixed, grant_view, insert, nth, people

BASE = "/api/v1/media/"
CHECK = ("mu",)
MiB = 1024 * 1024
LATER, PAST = "2099-01-01 00:00:00", "2020-01-01 00:00:00"


def mu_fixtures(db: str, seed: int) -> dict:
    fx = {"adm": admin(db)}
    fx["l1"], fx["q"], fx["r"], fx["own"] = people(db, seed, 0, 4)
    fx["ig"] = nth(sql(db, "SELECT id FROM interest_group ORDER BY id"), seed)[0]
    fx["since"] = datetime.now(timezone.utc).replace(tzinfo=None) - timedelta(seconds=5)
    return fx


def mu_setup(args, fx: dict, seed: int) -> None:
    fx["args"] = args
    for key in ("q", "r"):
        both(args, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, created_by, created_at)
                       SELECT %s, %s, r.id, 1, 1, %s, '{WHEN}' FROM role r WHERE r.title = 'IG Lead'""",
             fixed(seed, "mu", f"role-{key}"), fx[key][0], fx[key][0])
    for n in range(19):
        insert(args, "media_asset", asset(seed, "mu", f"q-ready-{n}", fx["q"][0], "READY", LATER,
                                          mime_type="image/webp", size_bytes=1000, width=10, height=10))
        insert(args, "media_asset", asset(seed, "mu", f"r-open-{n}", fx["r"][0], "PENDING", LATER))
    for n in range(5):
        insert(args, "media_asset", asset(seed, "mu", f"r-old-{n}", fx["r"][0], "PENDING", PAST))


def owners(fx: dict) -> dict[str, str]:
    return {fx[k][0]: k for k in ("adm", "l1", "q", "r", "own")}


def mu_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return asset_rows(db, owners(meta["fx"]))


def forget_mu(args, fx: dict, seed: int) -> None:
    """The learners' media rows and roles, and the Admin's rows made since the setup, from both copies."""
    drop_assets(args, [fx[k][0] for k in ("l1", "q", "r", "own")])
    since, adm = fx["since"].strftime("%Y-%m-%d %H:%M:%S"), fx["adm"][0]
    both(args, f"DELETE FROM media_asset WHERE owner_id = %s AND created_at >= '{since}' AND id NOT IN "
               "(SELECT media_id FROM media_attachment)", adm)
    roles = (fixed(seed, "mu", "role-q"), fixed(seed, "mu", "role-r"))
    both(args, "DELETE FROM user_role_link WHERE id IN (%s, %s)", *roles)


def one(purpose="ig_cover", ctype="image/png", size=1000, **extra) -> dict:
    return {"purpose": purpose, "content_type": ctype, "size_bytes": size, **extra}


def mu_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "mu:", BASE, fx, seed, CHECK)

    def up(name, who, body, **extra):
        return add(name, "POST", "uploads/", who, body, view=grant_view, **extra)

    up("anonymous", None, one())
    up("learner ig_cover", "l1", one())
    up("admin ig_cover", "adm", one())
    up("admin ig_icon target", "adm", one("ig_icon", "image/jpeg", 4096, target_id=fx["ig"]))
    up("admin target blank", "adm", one("ig_icon", "image/webp", 1, target_id=""))
    up("admin target unknown", "adm", one(target_id=fixed(seed, "mu", "no-ig")))
    up("admin target number", "adm", one(target_id=5))
    up("admin target long", "adm", one(target_id="x" * 65))
    up("unknown purpose", "adm", one("banner"))
    up("purpose missing", "adm", {"content_type": "image/png", "size_bytes": 10})
    up("purpose number", "adm", one(5))
    up("gif", "adm", one(ctype="image/gif"))
    for name, size in (("size zero", 0), ("size text", "100"), ("size bool", True), ("size float", 1.5),
                       ("size negative", -1), ("size missing", None)):
        up(name, "adm", one(size=size))
    up("too big", "adm", one(size=5 * MiB + 1))
    up("largest", "adm", one("ig_icon", size=5 * MiB))
    up("files two", "adm", {"purpose": "ig_cover", "files": [one(), one()]})
    up("files empty", "adm", {"purpose": "ig_cover", "files": []})
    up("files text", "adm", {"purpose": "ig_cover", "files": "x"})
    up("files number item", "adm", {"purpose": "ig_cover", "files": [5]})
    up("files one", "adm", {"purpose": "ig_icon", "files": [{"content_type": "image/png", "size_bytes": 77}]})
    up("array body", "adm", [one()])
    up("form body", "adm", one(size="1000"), form=True)
    up("user_cover own", "own", one("user_cover"))
    up("user_cover own target", "own", one("user_cover", "image/jpeg", 2048, target_id=fx["own"][0]))
    up("user_cover other target", "own", one("user_cover", target_id=fx["l1"][0]))
    up("user_cover too big", "own", one("user_cover", size=5 * MiB + 1))
    up("quota ready 1", "q", one())
    up("quota ready 2", "q", one())
    up("quota pending last", "r", one())
    up("quota pending full", "r", one())
    reqs[-1]["after"] = lambda args: forget_mu(args, fx, seed)
    return reqs
