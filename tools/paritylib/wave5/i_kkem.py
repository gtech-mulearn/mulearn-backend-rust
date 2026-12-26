"""Wave 5b KKEM (`kk:`), part 1: fixtures, setup, rows, and the reads: KKEM's partner reads (`users/`,
`users/<muid>/`, `hackathon-stats/`, behind the DWMS row's key) and the two public link reads (`user/status/<enc>/`,
`user/<enc>/`). The writes (`authorization/`, `login/`, the 405 pairs) are in `i_kkem_links`.

Every request is in the write phase: the copies hold no DWMS row until the setup writes one with the test values
(`i_common.dwms_setup`). The setup adds verified links (fixed ids) for two members with IG links and approved and
unapproved IG karma, and an unverified link for a third user. A third member's link with a jsid that is not a
number is added only around the two requests that read it (Django's list fails on it, W5-KKM-16).

jsids name the KKEM fake's answer by their first two digits (`upstream.kkem_answer`): `80` accepted, `91` to `98`
the refusals and faults; then the seed and a three-digit number. Each link read comes from its own client address
(Rust limits them per client, W5-KKM-4); one request is the 31st from one address.

Rows (`kk`): the DWMS row's links (`link`: muid, jsid, verified, dwms_id), the links of the run's accounts to any
other integration (`other`) and the calls each server made to the KKEM fake (`call`).
"""

from __future__ import annotations

from ..core import placeholders, sql
from .i_common import (TOKEN, WHEN, adder, both, burst, calls, client, dwms_id, dwms_setup, fixed, headed, insert,
                       mark, members, people, query, seal, side)

BASE = "/api/v1/integrations/kkem/"
CHECK = ("kk",)
USERS = ("a", "b", "c", "o", "p", "t", "x", "y", "z")
LINK_RATE = 30  # Rust's link reads per client and minute (integrations::Limits::LINKS)


def jsid(code: str, seed: int, n: int) -> str:
    return f"{code}{seed}{n:03d}"


def plains(fx: dict, seed: int) -> dict:
    """The query string (or bytes) of every link the area sends, by name."""
    m, j = mark(seed), lambda code, n: jsid(code, seed, n)  # noqa: E731
    link = lambda js, d=None, mu=None: query([("jsid", js)] + ([("dwms_id", f"{m}-{d}")] if d else [])  # noqa: E731
                                             + ([("mu_id", mu)] if mu else []))
    out = {"a1": link(j("80", 3), "A1", fx["a"][1]), "a2": link(j("80", 4), "A2", fx["a"][1]),
           "b": link(j("80", 5), "B"), "b-other": link(j("80", 24), "B2"), "z": link(j("80", 9), "Z"),
           "o": link(j("80", 10), "O"), "m1-new": link(j("80", 23), "M1"), "m1-jsid": link(fx["m1jsid"], "T1"),
           "m2-jsid": link(fx["m2jsid"], "T2"), "t-extra": link(j("80", 25), "T3"), "no-dwms": link(j("80", 26)),
           "c91": link(j("91", 6), "C1"), "c92": link(j("92", 7), "C2"), "c93": link(j("93", 8), "C3"),
           "status": link(j("80", 11), "S", "kkem-known@mulearn"), "status-bare": link(j("80", 11), "S"),
           "status-blank": f"jsid={j('80', 11)}&dwms_id={m}-S&mu_id=", "padded": link(j("80", 12), "P", "pad@mulearn"),
           "letters": link(j("80", 21) + "ab", "L", "letters@mulearn"),
           "twice": f"jsid={j('80', 13)}&jsid={j('80', 14)}&dwms_id={m}-W", "unknown": f"jsid={j('80', 15)}&role=admin",
           "no-jsid": f"dwms_id={m}-N&mu_id=nojsid@mulearn", "zeros": link("00" + j("80", 20), "Z0"),
           "not-utf8": b"jsid=" + j("80", 16).encode() + b"&mu_id=\xff\xfe", "bad-pad": b"jsid=1&mu_id=xy\x00"}
    for code in ("91", "92", "93", "94", "95", "96", "97", "98"):
        out[f"d{code}"] = link(j(code, 17), "D")
    out["d80"] = link(j("80", 18), "D")
    return out


def kk_fixtures(db: str, seed: int) -> dict:
    fx = {k: row for k, row in zip(USERS, people(db, seed, 0, len(USERS)))}
    fx["m1"], fx["m2"], fx["m3"] = members(db, seed)
    fx["m1jsid"], fx["m2jsid"], fx["pjsid"] = jsid("80", seed, 1), jsid("80", seed, 2), jsid("80", seed, 22)
    fx["dwms"] = dwms_id(db, seed)
    fx["mark"] = mark(seed)
    since = sql(db, "SELECT MAX(updated_at) FROM karma_activity_log WHERE user_id = %s", fx["m1"][0])
    fx["since"] = since[0][0].replace(" ", "T")[:19]
    texts = plains(fx, seed)
    specs = [{"plain": p, "salt": f"{seed}/{name}", "raw": name == "bad-pad", "padded": name == "padded"}
             for name, p in texts.items()]
    specs.append({"plain": texts["status"], "salt": f"{seed}/wrong", "passphrase": "not-the-passphrase"})
    sealed = seal(specs)
    fx["links"] = dict(zip(list(texts) + ["wrong-key"], sealed))
    return fx


def link_row(seed: int, key: str, user: str, value: str, verified: int, dwms: str, row_id: str) -> dict:
    return {"id": fixed(seed, "kk", f"link-{key}"), "integration_id": row_id, "user_id": user,
            "integration_value": value, "verified": verified, "additional_field": f"{mark(seed)}-{dwms}",
            "created_at": WHEN, "updated_at": WHEN}


def kk_setup(args, fx: dict, seed: int) -> None:
    fx["args"], fx["servers"] = args, (args.django, args.rust)
    dwms_setup(args, fx["dwms"])
    insert(args, "integration_authorization", link_row(seed, "m1", fx["m1"][0], fx["m1jsid"], 1, "M1", fx["dwms"]))
    insert(args, "integration_authorization", link_row(seed, "m2", fx["m2"][0], fx["m2jsid"], 1, "M2", fx["dwms"]))
    insert(args, "integration_authorization", link_row(seed, "p", fx["p"][0], fx["pjsid"], 0, "P", fx["dwms"]))


def kk_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx = meta["fx"]
    mine = [fx[k][0] for k in (*USERS, "m1", "m2", "m3")]
    return sql(db, """SELECT 'link', u.muid, a.integration_value, a.verified, IFNULL(a.additional_field, '-')
                      FROM integration_authorization a JOIN user u ON u.id = a.user_id
                      WHERE a.integration_id = %s""", fx["dwms"]) + \
        sql(db, f"""SELECT 'other', u.muid, a.integration_id, a.integration_value FROM integration_authorization a
                    JOIN user u ON u.id = a.user_id WHERE a.integration_id <> %s
                    AND a.user_id IN ({placeholders(len(mine))})""", fx["dwms"], *mine) + \
        [["call", *c] for c in calls(side(db, fx), "/kkem/")]


def odd_member(fx: dict, seed: int) -> dict:
    """`before`/`after` that add the third member's verified link, whose jsid is not a number, in both copies
    around one request (INSERT IGNORE: `before` runs before each server's call)."""
    row = link_row(seed, "m3", fx["m3"][0], f"{mark(seed)}-DW7", 1, "M3", fx["dwms"])

    def before() -> None:
        names = ", ".join(row)
        both(fx["args"], f"INSERT IGNORE INTO integration_authorization ({names}) VALUES ({', '.join(['%s'] * len(row))})",
             *[str(v) for v in row.values()])

    def after(args) -> None:
        both(args, "DELETE FROM integration_authorization WHERE id = %s", row["id"])
    return {"before": before, "after": after}


def kk_partner_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "kk:", BASE, fx, seed, check=CHECK)
    key = {"token": TOKEN}
    add("users no header", "GET", "users/")
    add("users wrong key", "GET", "users/", token="parity-wrong-key")
    add("users key in capitals", "GET", "users/", token=TOKEN.upper())
    add("users empty key", "GET", "users/", **headed({"Authorization": "Bearer "}))
    add("users other scheme", "GET", "users/", **headed({"Authorization": f"Token {TOKEN}"}))
    add("users", "GET", "users/", **key)
    add("users since", "GET", f"users/?from_datetime={fx['since']}", **key)
    add("users since long ago", "GET", "users/?from_datetime=2020-01-01T00:00:00", **key)
    add("users since blank", "GET", "users/?from_datetime=", **key)
    add("users since bad", "GET", "users/?from_datetime=2026-13-01T00:00:00", **key)
    add("users since date only", "GET", "users/?from_datetime=2026-01-01", **key)
    add("users since repeated", "GET", "users/?from_datetime=bad&from_datetime=2020-01-01T00:00:00", **key)
    add("user m1", "GET", f"users/{fx['m1'][1]}/", **key)
    add("user m2", "GET", f"users/{fx['m2'][1]}/", **key)
    add("user unknown", "GET", "users/w5i-nobody@mulearn/", **key)
    add("user unverified", "GET", f"users/{fx['p'][1]}/", **key)
    add("user no header", "GET", f"users/{fx['m1'][1]}/")
    add("hackathon", "GET", "hackathon-stats/", **key)
    add("hackathon wrong key", "GET", "hackathon-stats/", token="parity-wrong-key")
    add("users non-numeric jsid", "GET", "users/", **key, **odd_member(fx, seed))
    add("user non-numeric jsid", "GET", f"users/{fx['m3'][1]}/", **key, **odd_member(fx, seed))
    return reqs


def kk_link_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "kk:", BASE, fx, seed, check=CHECK)
    links = fx["links"]

    def read(name: str, kind: str, link: str, **extra) -> dict:
        path = f"user/status/{link}/" if kind == "status" else f"user/{link}/"
        return add(name, "GET", path, client=client(seed, 100 + len(reqs)), **extra)

    for name in ("status", "status-bare", "status-blank", "padded", "wrong-key", "bad-pad", "not-utf8", "letters",
                 "twice", "unknown", "no-jsid"):
        read(f"status {name}", "status", links[name])
    read("status garbage", "status", "not-a-kkem-link")
    for code in ("80", "91", "92", "93", "94", "95", "96", "97", "98"):
        read(f"details {code}", "details", links[f"d{code}"])
    read("details zeros", "details", links["zeros"])
    read("details letters", "details", links["letters"])
    read("details garbage", "details", "not-a-kkem-link")
    last = read("status past the limit", "status", links["status"])
    last["before"] = burst(fx, last, LINK_RATE)
    return reqs
