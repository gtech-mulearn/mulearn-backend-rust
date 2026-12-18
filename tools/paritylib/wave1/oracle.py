"""Helpers the wave 1 rules share: the rows of an answer, orders and visibility read from the
database, and comparisons of rows that may sit on different pages or in a different order.

Every rule reads Django's copy: reads change no rows, and a corrupted Rust copy (the harness
self-test, PARITY_MUTATE_SQL) must not lend its own data to the rule that would excuse it.
"""

from __future__ import annotations

from ..core import canon, general, norm, placeholders, sql


def db(ctx: dict) -> str:
    return ctx["args"].dj_db


def response(res: dict):
    j = res["json"]
    return j.get("response") if isinstance(j, dict) else None


def ok(dj: dict, rs: dict) -> bool:
    return dj["status"] == 200 and rs["status"] == 200


def ids(rows: list, key: str = "id") -> list:
    return [r[key] for r in rows]


def same_rows(a: list, b: list) -> bool:
    """The same rows, in any order."""
    return sorted(canon(norm(r)) for r in a) == sorted(canon(norm(r)) for r in b)


def column(query: str, ctx: dict, *args: str) -> list[str]:
    return [r[0] for r in sql(db(ctx), query, *args)]


def common_rows_equal(a: list, b: list, key: str = "id") -> bool:
    """Rows present in both answers (by `key`) are identical."""
    by = {r[key]: canon(norm(r)) for r in a}
    return all(by[r[key]] == canon(norm(r)) for r in b if r[key] in by)


def reordered(dj_rows: list, rs_rows: list, expected: list, key: str = "id") -> bool:
    """Same rows as Django, in the order the database gives for the documented key."""
    return ids(rs_rows, key) == expected and same_rows(dj_rows, rs_rows)


def page_of(dj_rows: list, rs_rows: list, expected: list, key: str = "id") -> bool:
    """Rust's page holds exactly the expected rows, in order; rows both pages hold are identical."""
    return ids(rs_rows, key) == expected and common_rows_equal(dj_rows, rs_rows, key)


def query_of(req: dict) -> dict[str, str]:
    q = req["path"].partition("?")[2]
    return dict(p.partition("=")[::2] for p in q.split("&") if p)


def is_error(res: dict, status: int, text: str, code: int | None = None) -> bool:
    j = res["json"]
    return (res["status"] == status and isinstance(j, dict) and general(res) == [text]
            and j.get("statusCode") == (status if code is None else code))


# ---------------------------------------------------------------- events

def visible(ctx: dict, event_ids: list[str], viewer: str | None) -> set[str]:
    """ADR 0030 over the database: global for everyone; campus and company to a verified member of
    the organisation, ig to a member of the IG, campus_ig to someone who is both."""
    if not event_ids:
        return set()
    marks = placeholders(len(event_ids))
    if viewer is None:
        return set(column(f"SELECT id FROM events WHERE id IN ({marks}) AND scope = 'global'", ctx, *event_ids))
    orgs = set(column("SELECT org_id FROM user_organization_link WHERE user_id = %s AND verified = 1", ctx, viewer))
    igs = set(column("SELECT ig_id FROM user_ig_link WHERE user_id = %s", ctx, viewer))
    out = set()
    for eid, scope, org, ig in sql(db(ctx), f"SELECT id, scope, IFNULL(scope_org_id, ''), IFNULL(scope_ig_id, '') "
                                            f"FROM events WHERE id IN ({marks})", *event_ids):
        if scope == "global" or (scope in ("campus", "company") and org in orgs) or (scope == "ig" and ig in igs) \
                or (scope == "campus_ig" and org in orgs and ig in igs):
            out.add(eid)
    return out


def viewer_of(req: dict) -> str | None:
    v = req["meta"].get("viewer")
    return v[0] if v else None
