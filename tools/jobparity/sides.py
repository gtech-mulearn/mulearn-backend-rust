"""The two sides: Django's tasks through one long-lived driver process (`django_driver.py`), and the
Rust worker, `mulearn-worker run <job>` for a scheduled job, or a serving worker on a private queue
for the bulk achievement check (which `run` refuses: it is not scheduled).

Both take the settings of tools/run_django.sh and scripts/serve_rust.sh: the backend .env as the base
(its values are never read here), overridden by stand-ins so that nothing leaves the machine: dead
proxies, a dead media worker, empty push credentials, no Discord webhook, locmem mail, and the
harness's own Redis databases.
"""

from __future__ import annotations

import base64
import json
import os
import select
import signal
import subprocess
import time
import uuid
from pathlib import Path

from . import db

HERE = Path(__file__).resolve().parent
WS = HERE.parents[1]
ROOT = WS.parent.parent
DJANGO_DIR = Path(os.environ.get("JOBPARITY_DJANGO_DIR", ROOT / "_worktrees" / "be-wave4-baseline"))
VENV = Path(os.environ.get("DJANGO_VENV", Path.home() / ".cache/mulearn-rs/django-dev-venv"))
WORKER = Path(os.environ.get("JOBPARITY_WORKER", "/mnt/storage/mulearn-rs/target-w/debug/mulearn-worker"))
SYSTEM = "00000000-0000-4000-8000-000000000001"
DEAD = "http://127.0.0.1:9"
REDIS = "redis://127.0.0.1:6390"
QUEUE = "jobparity"

COMMON = {
    "REDIS_HOST": "127.0.0.1", "REDIS_PORT": "6390", "SYSTEM_ADMIN_ID": SYSTEM, "FIREBASE_CREDENTIALS": "",
    "MEDIA_GRANT_KEY_ID": "bench", "MEDIA_GRANT_PRIVATE_KEY": "bench", "MEDIA_SERVICE_SECRET": "bench",
    "MEDIA_PUBLIC_BASE_URL": "http://media.invalid", "MEDIA_CLEANUP_DRY_RUN": "false",
    "HTTPS_PROXY": DEAD, "HTTP_PROXY": DEAD, "https_proxy": DEAD, "http_proxy": DEAD,
    "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost",
}
DJANGO_ENV = {
    **COMMON, "DATABASE_NAME": "mu_jobs_dj", "DEBUG": "False", "ALLOWED_HOSTS": "*", "FROM_MAIL": "bench@example.test",
    "EMAIL_BACKEND": "django.core.mail.backends.locmem.EmailBackend", "MEDIA_WORKER_URL": "http://media-worker.invalid",
    "R2_PUBLIC_BASE_URL": "http://r2.invalid", "JOBPARITY_DJ_CACHE": f"{REDIS}/{db.DJ_CACHE}",
    "JOBPARITY_DJ_BROKER": f"{REDIS}/{db.DJ_BROKER}", "PYTHONUNBUFFERED": "1",
}
RUST_ENV = {
    **COMMON, "DATABASE_NAME": "mu_jobs_rs", "MULEARN_RS_ENV_FILE": str(ROOT / "mulearnbackend" / ".env"),
    "MEDIA_WORKER_URL": DEAD, "MULEARN_RS_FCM_BASE_URL": f"{DEAD}/fcm", "DISCORD_WEBHOOK_LINK": "",
    "MULEARN_RS_DISCORD_API": f"{DEAD}/discord", "MULEARN_RS_CELERY_BROKER": f"{REDIS}/{db.RS_BROKER}",
    "MULEARN_RS_DJANGO_CACHE_REDIS": f"{REDIS}/{db.RS_CACHE}", "MULEARN_RS_WORKER_SCHEDULE": "",
    "MULEARN_RS_LOG_FORMAT": "json", "RUST_LOG": "warn", "MULEARN_RS_MEDIA_ROOT": str(ROOT / "mulearnbackend/media"),
}


def stand_in_key() -> str:
    """A throwaway P-256 key for MEDIA_GRANT_PRIVATE_KEY: the Rust settings refuse a non-key, and the
    dead media worker never sees a grant."""
    return subprocess.run(["openssl", "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256"],
                          check=True, capture_output=True, text=True).stdout


RUST_ENV["MEDIA_GRANT_PRIVATE_KEY"] = stand_in_key()


class Django:
    """The driver process; `call` runs one task and returns its answer."""

    def __init__(self, log: Path, env: dict | None = None):
        self.log = open(log, "a")
        self.proc = subprocess.Popen([str(VENV / "bin" / "python"), str(HERE / "django_driver.py")],
                                     cwd=DJANGO_DIR, env={**os.environ, **DJANGO_ENV, **(env or {})},
                                     stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=self.log, text=True)
        ready = self._read(180)
        if not ready.get("ready"):
            raise RuntimeError(f"the Django driver did not start (see {log})")

    def _read(self, timeout: float) -> dict:
        ready, _, _ = select.select([self.proc.stdout], [], [], timeout)
        line = self.proc.stdout.readline() if ready else ""
        if not line:
            raise RuntimeError("the Django driver stopped answering")
        return json.loads(line)

    def call(self, task: str, kwargs: dict, args: list | None = None, follow: tuple = ()) -> dict:
        self.log.write(f"\n=== {task}\n")
        self.log.flush()
        request = {"task": task, "args": args or [], "kwargs": kwargs, "follow": list(follow)}
        self.proc.stdin.write(json.dumps(request) + "\n")
        self.proc.stdin.flush()
        return self._read(900)

    def close(self) -> None:
        self.proc.stdin.close()
        self.proc.wait(30)
        self.log.close()


def rust_run(task: str, log: Path) -> dict:
    """`mulearn-worker run <task>` on the Rust copy."""
    start = time.time()
    out = subprocess.run([str(WORKER), "run", task], env={**os.environ, **RUST_ENV}, capture_output=True, text=True,
                         timeout=900)
    end = time.time()
    with open(log, "a") as f:
        f.write(f"\n=== {task} (exit {out.returncode})\n{out.stdout}{out.stderr}")
    error = None if out.returncode == 0 else (out.stderr.strip() or out.stdout.strip())[-2000:]
    return {"result": out.stdout.strip()[-500:], "error": error, "start": start, "end": end}


def celery_message(task: str, kwargs: dict, args: list | None = None, queue: str = QUEUE) -> str:
    """A Celery protocol 2 message as kombu's Redis transport stores it (platform::celery::message)."""
    tid = str(uuid.uuid4())
    body = json.dumps([args or [], kwargs, {"callbacks": None, "errbacks": None, "chain": None, "chord": None}])
    return json.dumps({
        "body": base64.b64encode(body.encode()).decode(), "content-encoding": "utf-8",
        "content-type": "application/json",
        "headers": {"lang": "py", "task": task, "id": tid, "shadow": None, "eta": None, "expires": None,
                    "group": None, "group_index": None, "retries": 0, "timelimit": [None, None], "root_id": tid,
                    "parent_id": None, "argsrepr": "()", "kwargsrepr": "{}", "origin": "jobparity",
                    "ignore_result": False, "replaced_task_nesting": 0, "stamped_headers": None, "stamps": {}},
        "properties": {"correlation_id": tid, "reply_to": str(uuid.uuid4()), "delivery_mode": 2,
                       "delivery_info": {"exchange": "", "routing_key": queue}, "priority": 0,
                       "body_encoding": "base64", "delivery_tag": str(uuid.uuid4())},
    })


def rust_serve(task: str, kwargs: dict, log: Path) -> dict:
    """One message to a serving worker on the private queue; waits for the job's done or failed line."""
    env = {**os.environ, **RUST_ENV, "MULEARN_RS_WORKER_QUEUE": QUEUE, "MULEARN_RS_WORKER_NAME": QUEUE,
           "MULEARN_RS_WORKER_SCHEDULER": "false", "MULEARN_RS_WORKER_ADDR": "127.0.0.1:0", "RUST_LOG": "info"}
    proc = subprocess.Popen([str(WORKER)], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    lines, error, start = [], None, time.time()
    try:
        _serve(proc, task, kwargs, lines)
    except RuntimeError as e:
        error = f"{e}: {''.join(lines)[-1500:]}"
    finally:
        end = time.time()
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(60)
        except subprocess.TimeoutExpired:
            proc.kill()
        with open(log, "a") as f:
            f.write(f"\n=== {task} (served)\n" + "".join(lines))
    done = [line for line in lines if "bulk achievement check done" in line]
    return {"result": done[-1].strip()[-500:] if done else "", "error": error, "start": start, "end": end}


def _serve(proc, task: str, kwargs: dict, lines: list[str]) -> None:
    """Waits for the worker to serve, queues the message, and waits for the job's done line; a failed
    or slow job raises."""
    until = time.time() + 60
    while time.time() < until and not any("mulearn-worker serving" in line for line in lines):
        lines.append(_line(proc, until))
    db.redis(db.RS_BROKER, "LPUSH", QUEUE, celery_message(task, kwargs))
    until = time.time() + 900
    while time.time() < until:
        line = _line(proc, until)
        lines.append(line)
        if "bulk achievement check done" in line:
            return
        if '"level":"ERROR"' in line or ('"level":"WARN"' in line and task in line):
            raise RuntimeError("the job failed")
    raise RuntimeError("timed out waiting for the job")


def _line(proc, until: float) -> str:
    ready, _, _ = select.select([proc.stdout], [], [], max(0.1, until - time.time()))
    line = proc.stdout.readline() if ready else ""
    if not line and proc.poll() is not None:
        raise RuntimeError(f"the Rust worker exited ({proc.returncode})")
    return line


def rust_queued() -> list[list]:
    """What the Rust side left on its broker (task name, args, kwargs), then empties it."""
    out = []
    for key, items in db.redis_lists(db.RS_BROKER).items():
        for raw in items:
            try:
                msg = json.loads(raw)
                body = json.loads(base64.b64decode(msg["body"]))
                out.append([msg["headers"]["task"], body[0], body[1]])
            except (ValueError, KeyError, TypeError):
                out.append([f"(unreadable on {key})", [], {}])
        db.redis(db.RS_BROKER, "DEL", key)
    return out
