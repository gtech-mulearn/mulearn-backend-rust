"""A Celery worker that only records what it receives, for checking that
messages queued by Rust (platform::celery) are accepted by real Celery.

Usage (Django's dev venv has Celery 5.4):
    CELERY_ECHO_BROKER=redis://127.0.0.1:6390/15 CELERY_ECHO_OUT=/tmp/echo.jsonl \
        python -m celery -A celery_echo_worker worker --pool=solo -l warning
from this folder. Then run the ignored test `celery_worker_accepts_rust_messages`
with the same broker URL and output file.

Each task the Rust side queues is registered here under the same name as in
mu_celery, so the worker decodes it exactly as Django's worker would.
"""
import json
import os

from celery import Celery

app = Celery("celery_echo", broker=os.environ["CELERY_ECHO_BROKER"])
app.conf.task_ignore_result = True
OUT = os.environ["CELERY_ECHO_OUT"]


def _record(name, args, kwargs):
    with open(OUT, "a", encoding="utf-8") as f:
        f.write(json.dumps({"task": name, "args": args, "kwargs": kwargs}, ensure_ascii=False) + "\n")


@app.task(name="mu_celery.task.send_email")
def send_email(*args, **kwargs):
    _record("mu_celery.task.send_email", list(args), kwargs)


@app.task(name="mu_celery.task.onboard_user")
def onboard_user(*args, **kwargs):
    _record("mu_celery.task.onboard_user", list(args), kwargs)


@app.task(name="mu_celery.push_tasks.send_activity_push")
def send_activity_push(*args, **kwargs):
    _record("mu_celery.push_tasks.send_activity_push", list(args), kwargs)
