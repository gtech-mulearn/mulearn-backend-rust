"""Wave 5a `el:`: the error log viewer (Django `api/dashboard/error_log/`, Rust `admin::error_log`) under
`/api/v1/dashboard/error-log/`: the parsed `error.log` (`''`, `tab/`), the graph, a patch, the three files'
download and view, and clearing a file.

Both servers read the same folder, `$PARITY_APP_LOGS`, where Django also writes its own logs while the run goes on.
The read phase sends the access refusals, the 2 method/path pairs Django routes but always fails on, and the
parsed list of the live `error.log`, which holds the entries Django wrote for the run's own failures so far. The
write phase controls the files: each request that reads a file has a `before` hook that writes the file (in place,
see `b_logs`) before each server's call, so both servers read the same content and nothing Django wrote meanwhile
reaches either answer. The requests that write a file have none: a patch is followed by a list that reads both
servers' patch lines, and a clear's rows are its audit rows. Fellow and Tech Team are granted to two of the seed's
people (`staff_roles` adds the two roles). The last request removes the grants.
"""

from __future__ import annotations

from . import b_logs as logs
from .b_common import DASH, adder, admin, audits, broken, fixed, forget, people, quoted, role_link, staff_roles

EL = DASH + "error-log/"
ACTIONS = ("ERROR_LOG_CLEAR",)


def el_read_fixtures(db: str, seed: int) -> dict:
    return {"admin": admin(db), "learner": people(db, "el", seed, 1)[0]}


def el_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "el:", EL, fx, seed)
    add("r list live", "GET", "", "admin")
    for path, name in (("", "list"), ("graph/", "graph"), ("tab/", "tab"), ("view/error/", "view"),
                       ("error/", "download")):
        add(f"r {name} learner", "GET", path, "learner")
    add("r list anon", "GET", "")
    add("r clear learner", "POST", "clear/error/", "learner", {})
    add("r patch learner", "PATCH", f"patch/{logs.IDS['ig']}/", "learner", {})
    broken(add, [("PATCH", "", "list"), ("GET", f"patch/{logs.IDS['ig']}/", "patch")], "admin")  # W5-ERR-5
    return reqs


def el_write_fixtures(db: str, seed: int) -> dict:
    p = people(db, "el", seed, 5)
    muids = [p[3][1], p[4][1]]
    return {"admin": admin(db), "learner": p[0], "fellow": p[1], "tech": p[2],
            "logs": {"base": logs.base(muids), "secrets": logs.secrets(muids[0]), "forged": logs.forged(muids[1]),
                     "not_json": logs.not_json(muids[0])}}


def setup_el(args, fx: dict, seed: int) -> None:
    staff_roles(args, fx["admin"][0])
    role_link(args, seed, "el", "fellow", fx["fellow"][0], "Fellow")
    role_link(args, seed, "el", "tech", fx["tech"][0], "Tech Team")
    logs.write("error", logs.text(fx["logs"]["base"]))
    logs.write("request", logs.REQUEST_LOG)
    logs.write("root", logs.ROOT_LOG)
    logs.write("sql", logs.SQL_LOG)


def el_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "el:", EL, fx, seed)
    lg = fx["logs"]
    base = logs.writer({"error": logs.text(lg["base"])})
    for name, path, who in (("list", "", "admin"), ("tab", "tab/", "admin"), ("list fellow", "", "fellow"),
                            ("tab tech", "tab/", "tech")):
        add(f"w {name}", "GET", path, who, before=base)
    for kind in ("secrets", "forged", "not_json"):
        add(f"w list {kind}", "GET", "", "admin", before=logs.writer({"error": logs.text(lg[kind])}))  # W5-ERR-1/2/6
    add("w graph", "GET", "graph/", "tech", before=base)  # W5-ERR-7
    add("w graph empty", "GET", "graph/", "admin", before=logs.writer({"error": ""}))
    views = {"error": logs.text(lg["base"]), "request": logs.REQUEST_LOG, "root": logs.ROOT_LOG, "sql": logs.SQL_LOG}
    for name, content in views.items():
        add(f"w view {name}", "GET", f"view/{name}/", "fellow" if name == "request" else "admin",
            before=logs.writer({name: content}))  # root: W5-ERR-1; sql: W5-ERR-4
        add(f"w download {name}", "GET", f"{name}/", "admin", before=logs.writer({name: content}))
    add("w view nope", "GET", "view/nope/", "admin")
    add("w download nope", "GET", "nope/", "tech")
    add("w view secrets", "GET", "view/error/", "admin", before=logs.writer({"error": logs.text(lg["secrets"])}))
    # A patch, then the list both servers' patch lines change (no `before`: the file is the list's above).
    add("w list again", "GET", "", "admin", before=base)
    add("w patch", "PATCH", f"patch/{logs.IDS['user']}/", "admin", {})
    add("w list after patch", "GET", "", "admin")
    add("w patch upper", "PATCH", f"patch/{logs.IDS['ig'].upper()}/", "fellow", {})
    add("w patch bad id", "PATCH", "patch/not-hex/", "admin", {})  # W5-ERR-2
    add("w patch no slash", "PATCH", f"patch/{logs.IDS['slash']}", "tech", {})  # W5-ERR-8
    add("w list after patches", "GET", "", "admin")
    clear = adder(reqs, "el:", EL, fx, seed, check=("el",))
    for name, who, content in (("error", "admin", logs.text(lg["base"])), ("error fellow", "fellow", logs.text(lg["base"])),
                               ("error tech", "tech", logs.text(lg["base"])), ("root", "admin", logs.ROOT_LOG),
                               ("sql", "admin", logs.SQL_LOG), ("nope", "admin", None)):
        file = name.split()[0]
        extra = {"before": logs.writer({file: content})} if content is not None else {}
        clear(f"w clear {name}", "POST", f"clear/{file}/", who, {}, **extra)  # W5-ERR-3, W5-ERR-4
    reqs[-1]["after"] = lambda args: forget_el(args, fx, seed)
    return reqs


def el_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    """The clear audit rows the seed's staff wrote."""
    fx = meta["fx"]
    return audits(db, [fx[k][0] for k in ("admin", "fellow", "tech")], ACTIONS)


def forget_el(args, fx: dict, seed: int) -> None:
    forget(args, f"DELETE FROM user_role_link WHERE id IN ({quoted(fixed(seed, 'el', k) for k in ('role-fellow', 'role-tech'))})")
