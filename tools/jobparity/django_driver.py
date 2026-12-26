"""Runs Django's tasks for the job parity harness, one per request line, in one long-lived process.

Started by `sides.Django` with the backend checkout as the working directory and the Django venv's
python. Each stdin line is `{"task": "<dotted task name>", "kwargs": {...}}`; each answer is one JSON
line on the protocol stream (the original stdout): the task's result or error, the Celery messages it
queued and the mail it sent. Everything else the backend prints goes to stderr.

Before `django.setup()` the cache, the channel layer and the Celery broker are moved to the harness's
own Redis databases (JOBPARITY_DJ_CACHE, JOBPARITY_DJ_BROKER), and `apply_async` / `send_task` only
record the call: nothing is sent to a broker and no other process runs anything. A request may name
tasks to `follow`: a recorded call of one of them due within FOLLOW seconds runs next, as a worker would
run it (the campaign and engagement chains); every other recorded call is answered as left waiting.

For the queue-served jobs (JOBPARITY_REWRITE set) the outside URLs the backend hard-codes (Discord, FCM)
are rewritten to the local fakes and any other host is refused, and mail goes over SMTP to the local
sink on JOBPARITY_SMTP_PORT (no TLS, no login).
"""

import importlib
import json
import os
import sys
import time
import traceback
import urllib.parse
from datetime import datetime, timezone

PROTO = os.fdopen(os.dup(1), "w", buffering=1)
os.dup2(2, 1)
sys.stdout = sys.stderr
sys.path.insert(0, os.getcwd())
os.environ.setdefault("DJANGO_SETTINGS_MODULE", "mulearnbackend.settings")

from django.conf import settings  # noqa: E402

CACHE, BROKER = os.environ["JOBPARITY_DJ_CACHE"], os.environ["JOBPARITY_DJ_BROKER"]
for conf in settings.CACHES.values():
    if str(conf.get("LOCATION", "")).startswith("redis://"):
        conf["LOCATION"] = CACHE
for conf in getattr(settings, "CHANNEL_LAYERS", {}).values():
    if "hosts" in conf.get("CONFIG", {}):
        conf["CONFIG"]["hosts"] = [CACHE]
settings.CELERY_BROKER_URL = BROKER
settings.CELERY_RESULT_BACKEND = BROKER

import django  # noqa: E402

django.setup()

from celery import Celery  # noqa: E402
from celery.app.task import Task  # noqa: E402
from celery.exceptions import Retry  # noqa: E402
from django.core import mail  # noqa: E402

QUEUED = []
FOLLOW = 20
REWRITE = json.loads(os.environ.get("JOBPARITY_REWRITE") or "{}")
SMTP_PORT = os.environ.get("JOBPARITY_SMTP_PORT")


def plain(value):
    return json.loads(json.dumps(value, default=str))


def when(options) -> tuple:
    """(countdown seconds or None, eta as UTC ISO or None) of a queued call."""
    eta = options.get("eta")
    if isinstance(eta, datetime):
        eta = (eta if eta.tzinfo else eta.replace(tzinfo=timezone.utc)).astimezone(timezone.utc).isoformat()
    return options.get("countdown"), eta


def record_apply_async(self, args=None, kwargs=None, **options):
    QUEUED.append([self.name, plain(args or []), plain(kwargs or {}), *when(options)])


def record_send_task(self, name, args=None, kwargs=None, **options):
    QUEUED.append([name, plain(args or []), plain(kwargs or {}), *when(options)])


if REWRITE:
    import requests  # noqa: E402

    _request = requests.Session.request

    def local_only(self, method, url, *args, **kwargs):
        for prefix, target in REWRITE.items():
            if url.startswith(prefix):
                url = target + url[len(prefix):]
                break
        if urllib.parse.urlsplit(url).hostname not in ("127.0.0.1", "localhost"):
            raise requests.ConnectionError("jobparity: only the local fakes are reachable")
        return _request(self, method, url, *args, **kwargs)

    requests.Session.request = local_only

if SMTP_PORT:
    settings.EMAIL_BACKEND = "django.core.mail.backends.smtp.EmailBackend"
    settings.EMAIL_HOST, settings.EMAIL_PORT = "127.0.0.1", int(SMTP_PORT)
    settings.EMAIL_USE_TLS = settings.EMAIL_USE_SSL = False
    settings.EMAIL_HOST_USER = settings.EMAIL_HOST_PASSWORD = ""
    settings.EMAIL_TIMEOUT = 30


Task.apply_async = record_apply_async
Celery.send_task = record_send_task


def apply(call) -> tuple:
    """Runs one call: (result, error)."""
    module, name = call[0].rsplit(".", 1)
    task = getattr(importlib.import_module(module), name)
    try:
        return repr(task.apply(args=call[1], kwargs=call[2], throw=True).result)[:500], None
    except Retry as e:  # the eager retries already ran; Celery hands the last Retry back to the caller
        return f"retried: {e}"[:500], None
    except Exception:  # the harness reports it as an error item
        return None, traceback.format_exc(limit=6)[-3000:]


def soon(call) -> bool:
    countdown, eta = call[3], call[4]
    if eta:
        return (datetime.fromisoformat(eta) - datetime.now(timezone.utc)).total_seconds() <= FOLLOW
    return (countdown or 0) <= FOLLOW


def run(request):
    follow = set(request.get("follow") or [])
    pending = [[request["task"], request.get("args") or [], request.get("kwargs") or {}, None, None]]
    left, outcomes, first = [], [], None
    mail.outbox = []
    start = time.time()
    while pending and len(outcomes) < 50:
        call = pending.pop(0)
        QUEUED.clear()
        result, error = apply(call)
        first = first or (result, error)
        outcomes.append([call[0], "failed" if error else "done", (error or result or "")[-300:]])
        for queued in list(QUEUED):
            (pending if queued[0] in follow and soon(queued) else left).append(queued)
    end = time.time()
    sent = [[m.subject, list(m.to)] for m in getattr(mail, "outbox", [])]
    return {"result": first[0], "error": first[1], "queued": left, "outcomes": outcomes, "mail": sent,
            "start": start, "end": end}


PROTO.write(json.dumps({"ready": True}) + "\n")
for line in sys.stdin:
    if line.strip():
        PROTO.write(json.dumps(run(json.loads(line))) + "\n")
