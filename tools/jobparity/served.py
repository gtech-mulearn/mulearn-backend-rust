"""The Rust side of a queue-served job: a worker started for the one job, on its own queue in the
harness's broker database, sent the message Django's `delay()` would send.

The worker runs the job and whatever the job queues for itself (the next campaign chunk, the
engagement chunks). The run is over when the queue and the worker's processing list are empty and no
due entry is due within FOLLOW seconds; what is still waiting (a quiet-hours deferral, a retry) is
answered as left waiting, then removed. The worker is stopped in every case: SIGTERM, then SIGKILL,
and it is started to die with the harness (PR_SET_PDEATHSIG), so none outlives a failed run.
"""

from __future__ import annotations

import base64
import ctypes
import json
import os
import signal
import subprocess
import threading
import time
from datetime import datetime, timezone
from pathlib import Path

from . import db, sides

QUEUE = "jobparity-y"
NAME = "jobparity-y"
FOLLOW = 20
IDLE_TIMEOUT = 240
KEYS = (QUEUE, f"{QUEUE}:processing:{NAME}", f"{QUEUE}:due")
# One round trip: the queue's length, the processing list's, and the due entries due within ARGV[1].
IDLE = ("return {redis.call('LLEN', KEYS[1]), redis.call('LLEN', KEYS[2]), "
        "redis.call('ZCOUNT', KEYS[3], '-inf', ARGV[1])}")
OUTCOMES = {"job done": "done", "job failed; retrying": "retrying", "job failed": "failed",
            "arguments refused; message dropped": "refused", "message refused and dropped": "refused",
            "unregistered task dropped": "unregistered", "expired message dropped": "expired"}


def die_with_parent() -> None:
    """In the child before exec: SIGTERM when the harness dies (prctl PR_SET_PDEATHSIG)."""
    ctypes.CDLL("libc.so.6", use_errno=True).prctl(1, signal.SIGTERM)


def busy() -> list[int]:
    horizon = int((time.time() + FOLLOW) * 1000)
    out = db.redis(db.RS_BROKER, "EVAL", IDLE, "3", *KEYS, str(horizon))
    return [int(x) for x in out.split()]


def decode(raw: str) -> list:
    """[task, args, kwargs] of a broker message."""
    msg = json.loads(raw)
    body = json.loads(base64.b64decode(msg["body"]))
    return [msg["headers"]["task"], body[0], body[1]]


def leftovers() -> list[list]:
    """What the worker left waiting: [task, args, kwargs, None, eta ISO], then the keys are removed."""
    out = []
    lines = [x for x in db.redis(db.RS_BROKER, "ZRANGE", KEYS[2], "0", "-1", "WITHSCORES").splitlines() if x]
    for raw, score in zip(lines[0::2], lines[1::2]):
        eta = datetime.fromtimestamp(int(float(score)) / 1000, timezone.utc).isoformat()
        out.append([*decode(raw), None, eta])
    for raw in filter(None, db.redis(db.RS_BROKER, "LRANGE", KEYS[0], "0", "-1").splitlines()):
        out.append([*decode(raw), None, None])
    db.redis(db.RS_BROKER, "DEL", *KEYS)
    return out


def outcome(line: str) -> list | None:
    try:
        entry = json.loads(line)
    except ValueError:
        return None
    status = OUTCOMES.get(entry.get("message", ""))
    if not status:
        return None
    task = entry.get("task") or (entry.get("span") or {}).get("task") or "?"
    return [task, status, str(entry.get("error") or entry.get("reason") or "")[-300:]]


def serve(task: str, kwargs: dict, env: dict, log: Path) -> dict:
    """Runs `task(**kwargs)` on a worker started for it; answers like the Django side."""
    env = {**os.environ, **sides.RUST_ENV, **env, "MULEARN_RS_WORKER_QUEUE": QUEUE, "MULEARN_RS_WORKER_NAME": NAME,
           "MULEARN_RS_WORKER_SCHEDULER": "false", "MULEARN_RS_WORKER_ADDR": "127.0.0.1:0", "RUST_LOG": "info"}
    proc = subprocess.Popen([str(sides.WORKER)], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            text=True, preexec_fn=die_with_parent)
    lines: list[str] = []
    reader = threading.Thread(target=lambda: lines.extend(iter(proc.stdout.readline, "")), daemon=True)
    reader.start()
    error, start = None, time.time()
    try:
        until = time.time() + 60
        while not any("mulearn-worker serving" in line for line in lines):
            if proc.poll() is not None or time.time() > until:
                raise RuntimeError(f"the Rust worker did not serve (exit {proc.poll()})")
            time.sleep(0.1)
        start = time.time()
        db.redis(db.RS_BROKER, "LPUSH", QUEUE, sides.celery_message(task, kwargs, queue=QUEUE))
        until, quiet = time.time() + IDLE_TIMEOUT, 0
        while quiet < 2:
            if proc.poll() is not None:
                raise RuntimeError(f"the Rust worker exited ({proc.returncode})")
            if time.time() > until:
                raise RuntimeError(f"the Rust worker was still busy after {IDLE_TIMEOUT}s: {busy()}")
            quiet = quiet + 1 if not any(busy()) else 0
            time.sleep(0.3)
    except RuntimeError as e:
        error = f"{e}: {''.join(lines)[-1500:]}"
    finally:
        end = time.time()
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(30)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(10)
        reader.join(5)
        with open(log, "a") as f:
            f.write(f"\n=== {task} (served)\n" + "".join(lines))
    outcomes = [o for o in map(outcome, lines) if o]
    return {"result": " ".join(f"{o[0].rsplit('.', 1)[-1]}={o[1]}" for o in outcomes)[-500:], "error": error,
            "queued": leftovers(), "outcomes": outcomes, "start": start, "end": end}
