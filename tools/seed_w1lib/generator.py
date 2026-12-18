"""The two generators: seed.py's, replayed in process to learn the base ids, and this layer's own.

seed.py is a script, not a package module, so it is loaded from its file next to seed_w1.py.
"""

from __future__ import annotations

import datetime as dt
import importlib.util
import random
import uuid
from pathlib import Path

_spec = importlib.util.spec_from_file_location("seed", Path(__file__).resolve().parent.parent / "seed.py")
seed = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(seed)
SYSTEM_ID, sql = seed.SYSTEM_ID, seed.sql

B62 = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"


class Base(seed.Gen):
    """seed.py's generator, recording rows instead of writing SQL. Row values are built before
    insert() is called, so the random stream, and so every id, is exactly seed.py's."""

    def __init__(self, s: int, today: dt.date):
        super().__init__(s, today)
        self.rows: dict[str, list[dict]] = {}

    def insert(self, table: str, cols: list[str], rows: list[tuple]) -> None:
        self.rows.setdefault(table, []).extend(dict(zip(cols, r)) for r in rows)


class Gen:
    """The layer's own seeded stream, separate from seed.py's. Every draw of the layer goes through
    it, so the order of the draws (not just their number) fixes every id and value."""

    def __init__(self, s: int, now: dt.datetime):
        self.rng = random.Random(f"seed_w1:{s}")
        self.now = now
        self.out: list[str] = []

    def uid(self) -> str:
        return str(uuid.UUID(int=self.rng.getrandbits(128), version=4))

    def token(self, prefix: str) -> str:
        return prefix + "".join(self.rng.choice(B62) for _ in range(22))

    def chance(self, p: float) -> bool:
        return self.rng.random() < p

    def weighted(self, pairs: list[tuple]):
        return self.rng.choices([v for v, _ in pairs], weights=[w for _, w in pairs])[0]

    def at(self, lo_days: float, hi_days: float) -> dt.datetime:
        """A time between now+lo and now+hi days, on a quarter hour."""
        q = self.rng.randint(int(lo_days * 96), int(hi_days * 96))
        return self.now + dt.timedelta(minutes=15 * q)

    def insert(self, table: str, cols: list[str], rows: list[tuple]) -> None:
        for r in rows:
            assert len(r) == len(cols), (table, r)
        seed.Gen.insert(self, table, cols, rows)
