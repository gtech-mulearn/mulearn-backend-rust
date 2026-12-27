#!/usr/bin/env python3
"""Offline replay: classify the REGRESSIONs of a saved parity run again with the current RULES.

    tools/parity_replay.py --in RUN.json [--waves 4] [--only PREFIX ...] [--show N] [--out NEW.json]

The run must have been made with `--bodies`. No server is started and nothing is sent: each saved
REGRESSION is matched to its request (rebuilt from the wave's fixtures on the copies, by name, method
and path) and given to the same `classify` as a live run, with the saved answers and diffs. Rules that
read the copies see them as the run left them, and a live run keeps at most 20 diffs per request, so a
replay is a fast check while rules are written; the confirming live run is what counts. With --out it
writes the run with the replayed verdicts, each changed one marked `"replayed": true`: exact for rules
that read no database, which is the only case to publish it for.
"""

from __future__ import annotations

import argparse
import collections
import json

from paritylib import wave0, wave1, wave2, wave3, wave4
from paritylib.core import classify

WAVES = {0: wave0, 1: wave1, 2: wave2, 3: wave3, 4: wave4}


def requests_of(wave, db: str, seed: int) -> tuple[dict[tuple[str, str, str], dict], dict]:
    """Every request the wave sends for a seed, by (name, method, path), and the fixtures."""
    fx = wave.fixtures(db, seed)
    reqs = wave.read_requests(fx, seed) + wave.write_requests(fx, seed)
    return {(r["name"], r["method"], r["path"]): r for r in reqs}, fx


def record(res: dict, verdict: str, why: list[str]) -> bool:
    """Writes a replayed verdict into a saved result; a changed one is marked `replayed`. True if changed.

    >>> res = {"verdict": "REGRESSION", "why": []}
    >>> record(res, "INTENDED", ["W2-NTF-42: limits"]), res["verdict"], res["replayed"]
    (True, 'INTENDED', True)
    """
    changed = res["verdict"] != verdict
    res["verdict"], res["why"] = verdict, why
    if changed:
        res["replayed"] = True
    return changed


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--in", dest="src", required=True)
    ap.add_argument("--waves", type=int, nargs="+", default=[4], choices=sorted(WAVES))
    ap.add_argument("--only", nargs="+", default=[], metavar="PREFIX")
    ap.add_argument("--show", type=int, default=0, help="print the first N remaining REGRESSIONs with diffs")
    ap.add_argument("--dj-db", default="mu_parity_dj")
    ap.add_argument("--rs-db", default="mu_parity_rs")
    ap.add_argument("--django", default="http://127.0.0.1:8101")
    ap.add_argument("--rust", default="http://127.0.0.1:8201")
    ap.add_argument("--out", help="write the run with the replayed verdicts here")
    args = ap.parse_args()

    run = json.load(open(args.src))
    names = {WAVES[w].NAME: WAVES[w] for w in args.waves}
    left, counts, missing = [], collections.Counter(), 0
    for entry in run["seeds"]:
        seed = entry["seed"]
        built = {n: requests_of(w, args.dj_db, seed) for n, w in names.items()}
        for res in entry["results"]:
            if res["wave"] not in names or res["verdict"] != "REGRESSION":
                continue
            if args.only and not res["name"].startswith(tuple(args.only)):
                continue
            index, fx = built[res["wave"]]
            req = index.get((res["name"], res["method"], res["path"]))
            if req is None or "bodies" not in res:
                missing += 1
                continue
            dj = {"status": res["status"][0], "json": res["bodies"]["dj"], "headers": {}}
            rs = {"status": res["status"][1], "json": res["bodies"]["rs"], "headers": {}}
            ctx = {"seed": seed, "fx": fx, "args": args}
            verdict, why = classify(req, dj, rs, res["diffs"], ctx, names[res["wave"]].RULES)
            counts[verdict] += 1
            record(res, verdict, why)
            if verdict == "REGRESSION":
                left.append((seed, res))
    print(f"replayed {sum(counts.values())}: INTENDED {counts['INTENDED']}  REGRESSION {counts['REGRESSION']}"
          f"  (not matched to a request: {missing})")
    by = collections.Counter(r["name"].split(":")[0] for _, r in left)
    print("remaining by prefix:", dict(sorted(by.items())))
    for seed, r in left[:args.show]:
        print(f"\nseed {seed} {r['name']}  {r['method']} {r['path']}  status {r['status']}")
        for d in r["diffs"][:8]:
            print(f"  {d['path']}: dj={json.dumps(d['dj'])[:160]}  rs={json.dumps(d['rs'])[:160]}")
    if args.out:
        with open(args.out, "w") as fh:
            json.dump(run, fh)
        print("wrote", args.out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
