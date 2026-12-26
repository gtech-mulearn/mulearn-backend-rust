"""Wave 5b KKEM (`kk:`), part 2: the writes. `authorization/` (a link request, logged in on Rust, W5-KKM-1),
`login/` (the password login through the fake authserver, and with `param` the account link) and the method/path
pairs Django routes but cannot serve (W5-KKM-8, -9).

Users (`i_kkem.USERS`): `a` requests links (five requests, Rust's hourly limit per user); `z` is named by an
anonymous request and `o` by `a` (Rust refuses both, W5-KKM-1); `t` and `x` send refused bodies; `y` sends one request
past Rust's limit; `b` logs in and links (on Rust: Django refuses the `password` field of a link login); `c` tries
links KKEM refuses or that are taken. The members (`m1`, `m2`) hold verified links from the setup. Each login comes
from its own client address (Rust's login limit is per client, W5-KKM-5). Left out: the authserver's bare 401
`{"hasError": true}` (`plain@mulearn.test`), which Django reads as a refusal and Rust as a fault (no W5 id).

The last request removes the seed's links and the DWMS row the setup inserted, from both copies.
"""

from __future__ import annotations

from .i_common import adder, burst, chain, client, fixed, forget, quoted
from .i_kkem import BASE, CHECK, USERS, kk_link_read_requests, kk_partner_requests

PASSWORD = "w5i-parity-password"
REQUEST_RATE = 5  # Rust's link requests per user and hour (integrations::Limits::REQUESTS)


def kk_request_requests(fx: dict, seed: int, add) -> None:
    links = fx["links"]
    body = lambda who, link, by=1: {"emailOrMuid": fx[who][by], "param": links[link]}  # noqa: E731
    add("request anonymous", "POST", "authorization/", None, body("z", "z"))
    add("request", "POST", "authorization/", "a", body("a", "a1"))
    add("request new link", "POST", "authorization/", "a", body("a", "a2"))
    add("request by email", "POST", "authorization/", "a", body("a", "a2", by=2))
    add("request jsid taken", "POST", "authorization/", "a", body("a", "m1-jsid"))
    add("request other account", "POST", "authorization/", "a", body("o", "o"))
    add("request already linked", "POST", "authorization/", "m1", body("m1", "m1-new"))
    add("request jsid held", "POST", "authorization/", "t", body("t", "m2-jsid"))
    add("request unknown field", "POST", "authorization/", "t", {**body("t", "t-extra"), "link_note": "w5i"})
    add("request missing param", "POST", "authorization/", "t", {"emailOrMuid": fx["t"][1]})
    add("request bad link", "POST", "authorization/", "t", {"emailOrMuid": fx["t"][1], "param": "not-a-kkem-link"})
    add("request no dwms_id", "POST", "authorization/", "x", body("x", "no-dwms"))
    add("request form body", "POST", "authorization/", "x", body("x", "t-extra"), form=True)
    add("request array body", "POST", "authorization/", "x", [1, 2])
    last = add("request past the limit", "POST", "authorization/", "y", {**body("y", "t-extra"), "link_note": "w5i"})
    last["before"] = burst(fx, last, REQUEST_RATE)


def kk_login_requests(fx: dict, seed: int, add) -> None:
    links, n = fx["links"], [0]

    def login(name: str, body, **extra) -> dict:
        n[0] += 1
        return add(name, "POST", "login/", None, body, client=client(seed, 200 + n[0]), **extra)

    b, c = fx["b"][1], fx["c"][1]
    login("login empty", {})
    login("login no password", {"emailOrMuid": b})
    login("login", {"emailOrMuid": b, "password": PASSWORD})
    login("login refused", {"emailOrMuid": "w5i-nobody@parity.example", "password": PASSWORD})
    login("login service page", {"emailOrMuid": "html@mulearn.test", "password": PASSWORD})
    login("login form", {"emailOrMuid": b, "password": PASSWORD}, form=True)
    login("login array body", [1])
    login("login link", {"emailOrMuid": b, "password": PASSWORD, "param": links["b"]})
    login("login link again", {"emailOrMuid": b, "password": PASSWORD, "param": links["b"]})
    login("login link other jsid", {"emailOrMuid": b, "password": PASSWORD, "param": links["b-other"]})
    for name, link in (("kkem refuses", "c91"), ("kkem page", "c92"), ("kkem no status", "c93"),
                       ("jsid taken", "m1-jsid"), ("no dwms_id", "no-dwms")):
        login(f"login link {name}", {"emailOrMuid": c, "password": PASSWORD, "param": links[link]})
    login("login link bad param", {"emailOrMuid": c, "password": PASSWORD, "param": "not-a-kkem-link"})


def forget_kk(args, fx: dict, seed: int) -> None:
    users = [fx[k][0] for k in USERS + ("m1", "m2", "m3")]
    forget(args, f"DELETE FROM integration_authorization WHERE integration_id = '{fx['dwms']}' "
                 f"AND user_id IN ({quoted(users)})",
           f"DELETE FROM integration WHERE id = '{fixed(seed, 'kk', 'dwms')}'")


def kk_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs = kk_partner_requests(fx, seed) + kk_link_read_requests(fx, seed)
    add = adder(reqs, "kk:", BASE, fx, seed, check=CHECK)
    kk_request_requests(fx, seed, add)
    kk_login_requests(fx, seed, add)
    add("405 POST authorization/<token>/", "POST", "authorization/w5i-not-a-token/", None, {})
    add("405 PATCH authorization/", "PATCH", "authorization/", None, {})
    add("405 PATCH authorization/<token>/", "PATCH", "authorization/w5i-not-a-token/", None, {})
    add("GET authorization/<token>/", "GET", "authorization/w5i-not-a-token/")
    add("GET login/", "GET", "login/")
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_kk(args, fx, seed))
    return reqs
