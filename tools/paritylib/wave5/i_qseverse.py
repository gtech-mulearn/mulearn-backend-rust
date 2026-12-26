"""Wave 5b QSeverse (`qs:`): `/api/v1/integrations/qseverse/` on both servers, against the QSeverse fake on 8199
(scripts/parity_run.sh gives both servers its URL and test key in a wave 5 run).

Users: `h` holds the setup's achievements (fixed ids, names `W5I<seed> …`, template ids `w5i<seed>-…`): a `has_vc`
badge, a `has_vc` badge with an empty description (W5-QSV-5), one without `has_vc`, and two whose template ids make
the fake fail (`-down`, a 500; `-html`, a page that is not JSON); `n` holds none; the seed's Admin has
`achievement.manage`. Rust's QSeverse views need a login, the caller's own μID or `achievement.manage` (W5-QSV-1
to -4), so most refusals are Rust's alone.

Rows (`qs`): the calls each server made to the QSeverse fake (paths with their queries, the key, the JSON
payload). The last request removes the seed's achievements and their holdings from both copies.
"""

from __future__ import annotations

from .i_common import WHEN, adder, admin, calls, chain, fixed, forget, insert, mark, people, quoted, side, slug

BASE = "/api/v1/integrations/qseverse/"
CHECK = ("qs",)
# name -> (has_vc, description)
ACHIEVEMENTS = {"badge": (1, "Earned in a parity run"), "blank": (1, ""), "plain": (0, "No credential here"),
                "down": (1, "The partner is down"), "html": (1, "The partner answers a page")}


def template(seed: int, name: str) -> str:
    return f"{slug(seed)}{name}"


def title(seed: int, name: str) -> str:
    return f"{mark(seed)} {name.capitalize()} Badge"


def qs_fixtures(db: str, seed: int) -> dict:
    fx = dict(zip(("h", "n"), people(db, seed, 9, 2)))
    fx["admin"] = admin(db)
    fx["ach"] = {name: fixed(seed, "qs", f"ach-{name}") for name in ACHIEVEMENTS}
    fx["logs"] = {name: fixed(seed, "qs", f"log-{name}") for name in ACHIEVEMENTS}
    return fx


def qs_setup(args, fx: dict, seed: int) -> None:
    fx["args"] = args
    by = fx["admin"][0]
    for n, (name, (has_vc, description)) in enumerate(ACHIEVEMENTS.items()):
        insert(args, "achievement", {"id": fx["ach"][name], "name": title(seed, name), "level_id": None,
                                     "description": description, "icon": None, "has_vc": has_vc, "tags": "[]",
                                     "type": "Badge", "updated_by": by, "updated_at": WHEN, "created_by": by,
                                     "created_at": WHEN, "template_id": template(seed, name)})
        insert(args, "user_achievements_log", {"id": fx["logs"][name], "user_id": fx["h"][0],
                                               "achievement_id": fx["ach"][name], "is_issued": 0, "vc_url": None,
                                               "updated_by": by, "updated_at": WHEN, "created_by": by,
                                               "created_at": f"2026-12-05 09:00:0{n}"})


def qs_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return calls(side(db, meta["fx"]), "/qs/")


def forget_qs(args, fx: dict) -> None:
    forget(args, f"DELETE FROM user_achievements_log WHERE id IN ({quoted(list(fx['logs'].values()))})",
           f"DELETE FROM achievement WHERE id IN ({quoted(list(fx['ach'].values()))})")


def did(muid: str, n: int = 1) -> str:
    """A DID the fake's search gives the μID `muid`."""
    return f"did:parity:{muid}:{n}"


def vc(fx: dict, seed: int, who: str = "h", name: str = "badge", **over) -> dict:
    """An issue body as the dashboard sends it: `who`'s own DID, name and email, and the achievement `name`'s
    title, description and template; `over` replaces subject fields (`type`, `did`, `full_name`, `email`) or
    `credential` (the whole `credential_info`)."""
    user = fx[who]
    subject = {"type": "Badge", "did": did(user[1]), "full_name": user[3], "email": user[2]}
    subject.update({k: v for k, v in over.items() if k != "credential"})
    credential = over.get("credential", {"name": title(seed, name), "description": ACHIEVEMENTS[name][1]})
    return {"subject_info": subject, "credential_info": credential, "template_id": template(seed, name)}


def qs_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "qs:", BASE, fx, seed, check=CHECK)
    h, n = fx["h"], fx["n"]
    for route in ("qs-credentials/", "connected-users/"):
        what = route.split("/")[0]
        add(f"{what} anonymous", "GET", route)
        add(f"{what} learner", "GET", route, "n")
        add(f"{what} admin", "GET", route, "admin")
        add(f"{what} admin again", "GET", route, "admin")
    search = "connected-users/search"
    add("search anonymous no key", "GET", search)
    add("search anonymous", "GET", f"{search}?key=muid&value={h[1]}")
    add("search no value", "GET", f"{search}?key=muid", "h")
    add("search blank value", "GET", f"{search}?key=muid&value=", "h")
    add("search own", "GET", f"{search}?key=muid&value={h[1]}", "h")
    add("search other", "GET", f"{search}?key=muid&value={n[1]}", "h")
    add("search by email", "GET", f"{search}?key=email&value={h[2]}", "h")
    add("search repeated value", "GET", f"{search}?key=muid&value={n[1]}&value={h[1]}", "h")
    issue = "issue-vc/"
    add("issue anonymous", "POST", issue, None, vc(fx, seed))
    add("issue", "POST", issue, "h", vc(fx, seed))
    add("issue client values", "POST", issue, "h",
        vc(fx, seed, full_name="Someone Else", email="someone.else@parity.example", phone="9000000001",
           credential={"name": "Gold Medal", "description": "Made up by the client"}))
    add("issue foreign did", "POST", issue, "h", vc(fx, seed, did=did("someone-else@mulearn")))
    add("issue not held", "POST", issue, "n", vc(fx, seed, who="n"))
    add("issue no credential", "POST", issue, "h", vc(fx, seed, name="plain"))
    add("issue empty", "POST", issue, "h", {})
    add("issue unknown field", "POST", issue, "h", {**vc(fx, seed), "send_email": False})
    add("issue bad type", "POST", issue, "h", vc(fx, seed, type="Medal"))
    add("issue blank description", "POST", issue, "h",
        vc(fx, seed, name="blank", credential={"name": title(seed, "blank"), "description": "Client text"}))
    add("issue partner down", "POST", issue, "h", vc(fx, seed, name="down"))
    add("issue partner page", "POST", issue, "h", vc(fx, seed, name="html"))
    add("POST qs-credentials/", "POST", "qs-credentials/", "admin", {})
    add("POST connected-users/", "POST", "connected-users/", "admin", {})
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_qs(args, fx))
    return reqs
