#!/usr/bin/env python3
"""A/B differential parity: Django dev (the baseline) against mulearn-api, request by request.

    tools/parity.py [--waves 0 1 2] [--seeds 1 2 3 4 5] [--reads-only] [--only PREFIX ...] [--bodies] [--out FILE]

Normally started by scripts/parity_run.sh, which makes the two database copies and starts both
servers; this script serves the fake authserver and Discord webhook on 127.0.0.1:8199, so nothing
leaves the machine. Per seed and wave it picks users, pages, searches, scopes and tokens from the
database, sends each request to both servers, normalises the two answers (key order, role sets,
rows inside one tie group, floats within EPSILON) and classes the request:

  MATCH       identical after normalisation;
  INTENDED    every difference is explained by a catalogued fix, and the rule that says so
              checked the data behind it (not just the status codes);
  REGRESSION  anything else.

Every seed's reads come first; then per seed each wave's writes, on rows no other seed touches:
the answers, the rows each write changes in its own copy and the Discord messages are compared.
Exits 1 if any request is a REGRESSION.

The harness is in tools/paritylib: `core` (database, fakes, HTTP, diff, classification, the run
loop) and one package per wave (`wave0` to `wave5`), each with its fixtures, requests and rules.
"""

from __future__ import annotations

import argparse
import collections
import json
import threading
from pathlib import Path

from paritylib import wave0, wave1, wave2, wave3, wave4, wave5
from paritylib.core import EPSILON, Upstream, run

HERE = Path(__file__).resolve().parent
WAVES = {0: wave0, 1: wave1, 2: wave2, 3: wave3, 4: wave4, 5: wave5}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--seeds", type=int, nargs="+", default=[1, 2, 3, 4, 5])
    ap.add_argument("--waves", type=int, nargs="+", default=[0, 1, 2], choices=sorted(WAVES))
    ap.add_argument("--django", default="http://127.0.0.1:8101")
    ap.add_argument("--rust", default="http://127.0.0.1:8201")
    ap.add_argument("--dj-db", default="mu_parity_dj")
    ap.add_argument("--rs-db", default="mu_parity_rs")
    ap.add_argument("--reads-only", action="store_true", help="skip the mutating writes")
    ap.add_argument("--only", nargs="+", default=[], metavar="PREFIX",
                    help="send only the requests whose name starts with one of these (e.g. cr:); wave 4 sets up only the selected areas, earlier waves set up all")
    ap.add_argument("--bodies", action="store_true", help="keep both answers of every REGRESSION in --out")
    ap.add_argument("--out", default=str(HERE.parent / "bench" / "results" / "parity.json"))
    args = ap.parse_args()

    upstream = Upstream()
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    waves = [WAVES[w] for w in args.waves]
    fxs = {(w.NAME, s): w.fixtures(args.dj_db, s) for w in waves for s in args.seeds}
    keep = lambda reqs: [r for r in reqs if not args.only or r["name"].startswith(tuple(args.only))]  # noqa: E731
    ctx = lambda w, s: {"seed": s, "fx": fxs[(w.NAME, s)], "args": args}  # noqa: E731
    seeds = [{"seed": s, "results": [r for w in waves
                                     for r in run(args, w, "read", keep(w.read_requests(fxs[(w.NAME, s)], s)), ctx(w, s))]}
             for s in args.seeds]
    # Writes after every seed's reads: a write changes karma, and Django's cached boards and Rust's
    # 60 s snapshot would then disagree for a while by design.
    if not args.reads_only:
        for entry in seeds:
            s = entry["seed"]
            for w in waves:
                w.setup_writes(args, fxs[(w.NAME, s)], s)
                entry["results"] += run(args, w, "write", keep(w.write_requests(fxs[(w.NAME, s)], s)), ctx(w, s), upstream)
    upstream.shutdown()

    total = collections.Counter()
    for s in seeds:
        c = collections.Counter(r["verdict"] for r in s["results"])
        total += c
        print(f"seed {s['seed']}: {len(s['results'])} requests  MATCH {c['MATCH']}  INTENDED {c['INTENDED']}  "
              f"REGRESSION {c['REGRESSION']}")
    why = collections.Counter(w.split(":")[0] for s in seeds for r in s["results"] for w in r["why"])
    print("total:", dict(total), " intended by rule:", dict(sorted(why.items())))
    regress = collections.Counter(f"{r['wave']} {r['name']}" for s in seeds for r in s["results"]
                                  if r["verdict"] == "REGRESSION")
    for name, n in regress.most_common():
        print(f"  REGRESSION x{n}: {name}")
    Path(args.out).write_text(json.dumps({"epsilon": EPSILON, "waves": args.waves, "seeds": seeds},
                                         ensure_ascii=False, indent=1, default=str))
    print(f"wrote {args.out}")
    return 1 if total["REGRESSION"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
