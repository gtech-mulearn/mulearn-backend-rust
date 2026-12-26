"""Runs Django's tasks for the job parity harness, one per request line, in one long-lived process.

Started by `sides.Django` with the backend checkout as the working directory and the Django venv's
python. Each stdin line is `{"task": "<dotted task name>", "kwargs": {...}}`; each answer is one JSON
line on the protocol stream (the original stdout): the task's result or error, the Celery messages it
queued and the mail it sent. Everything else the backend prints goes to stderr.

Before `django.setup()` the cache, the channel layer and the Celery broker are moved to the harness's
own Redis databases (JOBPARITY_DJ_CACHE, JOBPARITY_DJ_BROKER), and `apply_async` / `send_task` only
record the call: nothing is sent to a broker and no other process runs anything.
"""

import importlib
import json
import os
import sys
import time
import traceback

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
from django.core import mail  # noqa: E402

QUEUED = []


def plain(value):
    return json.loads(json.dumps(value, default=str))


def record_apply_async(self, args=None, kwargs=None, **options):
    QUEUED.append([self.name, plain(args or []), plain(kwargs or {})])


def record_send_task(self, name, args=None, kwargs=None, **options):
    QUEUED.append([name, plain(args or []), plain(kwargs or {})])


Task.apply_async = record_apply_async
Celery.send_task = record_send_task


def run(request):
    module, name = request["task"].rsplit(".", 1)
    task = getattr(importlib.import_module(module), name)
    QUEUED.clear()
    mail.outbox = []
    start = time.time()
    result, error = None, None
    try:
        result = repr(task.apply(kwargs=request.get("kwargs") or {}, throw=True).result)[:500]
    except Exception:  # the harness reports it as an error item
        error = traceback.format_exc(limit=6)[-3000:]
    end = time.time()
    sent = [[m.subject, list(m.to)] for m in getattr(mail, "outbox", [])]
    return {"result": result, "error": error, "queued": list(QUEUED), "mail": sent, "start": start, "end": end}


PROTO.write(json.dumps({"ready": True}) + "\n")
for line in sys.stdin:
    if line.strip():
        PROTO.write(json.dumps(run(json.loads(line))) + "\n")
