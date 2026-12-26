"""Wave 5a areas of lane C: karma vouchers (`kv`, `c_vouchers` and `c_vouchers_writes`) and donate (`dn`,
`c_donate`).

AREAS maps an area prefix (two letters, the request names start with "<area>:") to
(read fixtures, read requests, write fixtures, setup, write requests, rows); RULES lists (code, rule) pairs,
each wrapped with `wave5.scoped` to its own areas. The package imports this table before it defines `scoped`, so
each rule looks `scoped` up when it first runs (`_scoped`).
"""

from __future__ import annotations

from . import c_rules_donate, c_rules_vouchers
from .c_donate import dn_fixtures, dn_rows, dn_setup, dn_write_requests
from .c_vouchers import kv_read_fixtures, kv_read_requests, kv_rows, kv_setup, kv_write_fixtures
from .c_vouchers_writes import kv_write_requests


def _no_reads(fx: dict, seed: int) -> list[dict]:
    return []


def _scoped(prefixes: tuple[str, ...], rules) -> tuple:
    """`wave5.scoped(prefixes, rules)`, built when a rule first runs (the package is complete by then)."""
    def late(code, rule):
        made: list = []

        def run(*args):
            if not made:
                from . import scoped
                made.append(scoped(prefixes, ((code, rule),))[0][1])
            return made[0](*args)
        return code, run
    return tuple(late(code, rule) for code, rule in rules)


AREAS: dict = {
    "kv": (kv_read_fixtures, kv_read_requests, kv_write_fixtures, kv_setup, kv_write_requests, kv_rows),
    "dn": (dn_fixtures, _no_reads, dn_fixtures, dn_setup, dn_write_requests, dn_rows),
}
RULES: tuple = _scoped(("kv:",), c_rules_vouchers.RULES) + _scoped(("dn:",), c_rules_donate.RULES)
