"""Wave 5: the admin tools (`admin`: dynamic management, error log, task report, discord moderator), short links
(`links`), karma vouchers (`vouchers`) and donations (`donate`) of 5a; the integrations (`integrations`: kkem,
qseverse) and media of 5b.

Four tables of areas fill this package: `b_areas` (5a lane B: admin and links), `c_areas` (5a lane C: vouchers
and donate), `i_areas` (5b: integrations) and `m_areas` (5b: media). Each maps an area to (read fixtures,
read requests, write fixtures, setup, write requests, rows), as in wave 4, and lists its rules, each scoped to its
own area's requests. Reads use the seed's rows; writes run on rows
`setup_writes` adds with fixed ids, identically in both copies, and each area's last request of a seed removes
what the seed made.

Nothing here makes either server call outside the machine: Django's Razorpay client has a fixed origin, so the
donate areas send only requests answered before any Razorpay call (refused bodies, bad signatures, bank
transfers), and `scripts/parity_run.sh` gives both servers test Razorpay keys and a dead proxy for any other host.
"""

from . import b_areas, c_areas, i_areas, m_areas
from .scope import scoped

NAME = "wave5"
ROWS = "delta"

TABLES = (b_areas, c_areas, i_areas, m_areas)
AREAS = {area: f for t in TABLES for area, f in t.AREAS.items()}
assert len(AREAS) == sum(len(t.AREAS) for t in TABLES), "an area name is used by two lanes"
RULES = tuple(rule for t in TABLES for rule in t.RULES)
assert all(isinstance(r, tuple) and len(r) == 2 for r in RULES), "every rule is (code, rule)"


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
