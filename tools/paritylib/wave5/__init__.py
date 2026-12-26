"""Wave 5a: the admin tools (`admin`: dynamic management, error log, task report, discord moderator), short links
(`links`), karma vouchers (`vouchers`) and donations (`donate`).

Two tables of areas fill this package: `b_areas` (lane B: admin and links) and `c_areas` (lane C: vouchers and
donate). Each maps an area to (read fixtures, read requests, write fixtures, setup, write requests, rows), as in
wave 4, and lists its rules, each scoped to its own area's requests. Reads use the seed's rows; writes run on rows
`setup_writes` adds with fixed ids, identically in both copies, and each area's last request of a seed removes
what the seed made.

Nothing here makes either server call outside the machine: Django's Razorpay client has a fixed origin, so the
donate areas send only requests answered before any Razorpay call (refused bodies, bad signatures, bank
transfers), and `scripts/parity_run.sh` gives both servers test Razorpay keys and a dead proxy for any other host.
"""

from . import b_areas, c_areas

NAME = "wave5"
ROWS = "delta"

AREAS = {**b_areas.AREAS, **c_areas.AREAS}
assert len(AREAS) == len(b_areas.AREAS) + len(c_areas.AREAS), "an area name is used by both lanes"
RULES = b_areas.RULES + c_areas.RULES
assert all(isinstance(r, tuple) and len(r) == 2 for r in RULES), "every rule is (code, rule)"


def scoped(prefixes: tuple[str, ...], rules) -> tuple:
    """Each rule of an area runs only on that area's requests, so no rule reads another area's body."""
    def guard(rule):
        return lambda req, *rest: rule(req, *rest) if req["name"].startswith(prefixes) else None
    return tuple((code, guard(rule)) for code, rule in rules)


def fixtures(db: str, seed: int) -> dict:
    return {area: {"read": f[0](db, seed), "write": f[2](db, seed)} for area, f in AREAS.items()}


def read_requests(fx: dict, seed: int) -> list[dict]:
    return [r for area, f in AREAS.items() for r in f[1](fx[area]["read"], seed)]


def selected(area: str, only) -> bool:
    """An area runs when `--only` is empty or one of its prefixes falls in the area (`vc:` or `vc:w create`)."""
    tag = f"{area}:"
    return not only or any(p.startswith(tag) or tag.startswith(p) for p in only)


def setup_writes(args, fx: dict, seed: int) -> None:
    """Only the selected areas set up rows: an area left out of `--only` never sends the request that removes them."""
    for area, f in AREAS.items():
        if selected(area, getattr(args, "only", None)):
            f[3](args, fx[area]["write"], seed)


def write_requests(fx: dict, seed: int) -> list[dict]:
    return [r for area, f in AREAS.items() for r in f[4](fx[area]["write"], seed)]


def rows_for(db: str, check: str, req: dict) -> list[list[str]]:
    if check in AREAS:
        return AREAS[check][5](db, check, req["meta"])
    raise KeyError(check)


def hook_view(db: str, messages: list[str], req: dict) -> list[str]:
    return sorted(messages)


__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "scoped", "selected",
           "setup_writes", "write_requests"]
