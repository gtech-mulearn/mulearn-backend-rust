"""Wave 4d `lf:` register lookups and checks (wave 2's register rows): `user-country/`, `user-state/`,
`user-zone/` (W2-REG-17: Django answered `{}` for an unknown or empty parent, and the zone message said
"country"), `lc/user-validation/` (the `muid` header; another user's details need LC Reports or Admin) and
`email-verification/` (W2-REG-28: Rust limits a client to `EMAIL_RATE` checks an hour, Django has no limit).

Reads stay under the limit: the seed's email checks come from client `10.44.<seed>.1`. One write crosses it on
purpose from client `10.44.<seed>.2`: its `before` hook sends `EMAIL_RATE` copies first, so the request itself is
the client's 31st (Django 200, Rust 429).

Writes use what `setup_lf` adds in both copies: a country with no state, a country with one state that has no
zone (the parity seed has neither: one country, three states, two zones each), and the LC Reports holder.
`user-country/` is read only in the read phase: Django keeps it 10 minutes in the shared cache and Rust 60 s in
memory, so a country added later would show on one side only.
"""

from __future__ import annotations

import urllib.parse

from ..core import sql
from .d_common import EMAIL_RATE, burst, headed, mark, nth, target

R = "register/"
SUSPENDED = "COALESCE(u.suspended_at, u.suspended_by) IS NOT NULL"


def register_fixtures(db: str, seed: int) -> dict:
    states = sql(db, "SELECT s.name, c.name FROM state s JOIN country c ON c.id = s.country_id ORDER BY s.name")
    return {"country": nth(sql(db, "SELECT name FROM country ORDER BY name"), seed)[0],
            "state": nth(states, seed)[0],
            "suspended": target(db, seed, f"{SUSPENDED} AND u.email REGEXP '^[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+$'")}


def query(path: str, **params) -> str:
    return f"{R}{path}?{urllib.parse.urlencode(params)}" if params else f"{R}{path}"


def register_reads(add, fx: dict, seed: int) -> None:
    me, pub, susp = fx["c_pub"], fx["t_pub"], fx["suspended"]
    country, state = fx["country"], fx["state"]
    # places: one answer shape in Rust (W2-REG-17)
    add("r country anon", "GET", query("user-country/"))
    add("r country signed in", "GET", query("user-country/"), "c_pub")
    add("r country bad token", "GET", query("user-country/"), token="not-a-token")
    folded = country.lower() if seed % 2 else country.upper()
    for name, value in (("known", country), ("folded", folded), ("unknown", f"Nowhere {mark(seed)}"), ("empty", "")):
        add(f"r state {name}", "GET", query("user-state/", country=value))
    add("r state no param", "GET", query("user-state/"))
    for name, value in (("known", state), ("folded", state.lower()), ("unknown", f"Nowhere {mark(seed)}")):
        add(f"r zone {name}", "GET", query("user-zone/", state=value))
    add("r zone no param", "GET", query("user-zone/"))
    # lc/user-validation/: the muid header (Django's request.headers.get("muid"), stripped)
    lc = f"{R}lc/user-validation/"
    for name, who, muid in (("self", "c_pub", me[1]), ("other", "c_pub", pub[1]),
                            ("unknown", "c_pub", fx["nomuid"]), ("blank", "c_pub", "   "),
                            ("padded", "c_pub", f"  {me[1]}  "), ("admin other", "admin", pub[1]),
                            ("admin suspended", "admin", susp[1]), ("anon", None, me[1])):
        add(f"r lc {name}", "POST", lc, who, {}, **headed({"muid": muid}))
    add("r lc no header", "POST", lc, "c_pub", {})
    # email-verification/: public; suspended accounts count (Django's User.every)
    ev, client = f"{R}email-verification/", f"10.44.{seed}.1"
    for name, body in (("known", {"email": me[2]}), ("upper", {"email": me[2].upper()}),
                       ("suspended", {"email": susp[2]}), ("unknown", {"email": f"w4d{seed}-nobody@example.invalid"}),
                       ("missing", {}), ("number", {"email": 7})):
        add(f"r email {name}", "POST", ev, None, body, client=client)
    add("r email form", "POST", ev, None, {"email": me[2]}, client=client, form=True)


def places(seed: int) -> dict:
    m = mark(seed)
    return {"empty": f"{m} lf empty", "holder": f"{m} lf holder", "state": f"{m} lf state"}


def register_writes(add, fx: dict, seed: int) -> None:
    names = places(seed)
    add("w state empty country", "GET", query("user-state/", country=names["empty"]))  # W2-REG-17
    add("w state one state", "GET", query("user-state/", country=names["holder"]))
    add("w zone empty state", "GET", query("user-zone/", state=names["state"]))  # W2-REG-17: "country"
    lc = f"{R}lc/user-validation/"
    for name, muid in (("other", fx["t_pub"][1]), ("suspended", fx["suspended"][1]), ("self", fx["lcrep"][1])):
        add(f"w lc reports {name}", "POST", lc, "lcrep", {}, **headed({"muid": muid}))
    req = add("w email over the limit", "POST", f"{R}email-verification/", None, {"email": fx["t_pub"][2]},
              client=f"10.44.{seed}.2")
    req["before"] = burst(fx, req, EMAIL_RATE)
