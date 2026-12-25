"""Wave 4d `lf:` service routes: achievements `bulk-claim/`, the push campaign `send/` and the admin test push,
and `public/beat-test-count/`.

- `bulk-claim/`: Django's `BackendApiKeyPermission` reads `request.headers.get("Api-Key")`; both parity servers
  hold `parity-backend-key` (scripts/parity_run.sh). A request with the key queues a Celery job on the broker
  both servers share: `queued` catches each server's message, `lf_rows` compares the dates it carries
  (W2-IGA-69: Django queued a bound with a time as sent, Rust its date part) and the hook takes both messages
  off the broker again. No worker runs in parity, so no job is ever carried out.
- Push: both servers run with empty Firebase credentials, so a send and a test answer "not configured" (the
  test logs `PUSH_TEST_SEND` with that outcome first, in both). The campaigns are `setup_lf`'s; nothing here holds
  a credential, a device token or a push service's address. W2-NTF-10: a title that is not text.
- `public/beat-test-count/` reads Django's cache key `beat_test_count` (Redis db 1), not the broker; no beat
  runs in parity and parity_run.sh empties db 1 first, so both answer 0 until a write sets the key.
"""

from __future__ import annotations

from .d_common import BEAT, fixed, headed, hooks, mark, queued, redis

A, PUSH, BEAT_PATH = "dashboard/achievement/bulk-claim/", "push/admin/", "public/beat-test-count/"
KEY = "parity-backend-key"  # BACKEND_API_KEY of both parity servers; not a real key
CAMPAIGNS = ("draft", "scheduled", "sent")


def campaign(seed: int, key: str) -> str:
    return fixed(seed, f"campaign-{key}")


def ops_reads(add, fx: dict, seed: int) -> None:
    add("r beat anon", "GET", BEAT_PATH)
    add("r beat signed in", "GET", BEAT_PATH, "c_pub")
    add("r beat bad token", "GET", BEAT_PATH, token="not-a-token")
    # bulk-claim/ refused: nothing is queued
    window = {"date_from": f"2026-11-0{seed}", "date_to": f"2026-11-1{seed}"}
    for name, who, header in (("wrong key", None, {"Api-Key": "wrong-key"}), ("wrong key signed in", "c_pub",
                              {"Api-Key": "wrong-key"}), ("empty key", None, {"Api-Key": ""}),
                              ("no key", None, None), ("no key signed in", "c_pub", None)):
        add(f"r claim {name}", "POST", A, who, window, **(headed(header) if header else {}))
    # push: refused before any campaign or device is read
    add("r push test learner", "POST", f"{PUSH}test/", "c_pub", {})
    add("r push test anon", "POST", f"{PUSH}test/", None, {})
    add("r push send unknown", "POST", f"{PUSH}campaigns/{fixed(seed, 'campaign-none')}/send/", "admin", {})
    add("r push send learner", "POST", f"{PUSH}campaigns/{fixed(seed, 'campaign-none')}/send/", "c_pub", {})


def claim(add, name: str, who, body=None, **extra) -> None:
    """A bulk-claim with the key, whose queued job (if any) is compared and then removed."""
    req = add(f"w claim {name}", "POST", A, who, body, **extra)
    req.update(hooks(headed({"Api-Key": KEY}), queued(req)))


def ops_writes(add, fx: dict, seed: int) -> None:
    s = seed
    claim(add, "no body", None)  # yesterday on both sides (Django's server clock, Rust UTC)
    claim(add, "window", None, {"date_from": f"2026-11-0{s}", "date_to": f"2026-11-1{s}"})
    # W2-IGA-69: a bound with a time
    claim(add, "bound with time", None, {"date_from": f"2026-11-0{s}T10:30:00", "date_to": f"2026-11-1{s}"})
    claim(add, "bad date", None, {"date_from": f"2026-11-{s}"})
    claim(add, "reversed", None, {"date_from": f"2026-11-2{s}", "date_to": f"2026-11-0{s}"})
    claim(add, "date number", None, {"date_from": 20261101})
    claim(add, "list body", None, [f"2026-11-0{s}"])
    claim(add, "form", None, {"date_from": f"2026-10-0{s}", "date_to": f"2026-10-1{s}"}, form=True)
    claim(add, "key signed in", "plain", {"date_from": f"2026-09-0{s}", "date_to": f"2026-09-1{s}"})
    # campaign send/ on setup_lf's campaigns: "not configured" before the campaign's state is looked at
    c = f"{PUSH}campaigns/"
    add("w push send draft", "POST", f"{c}{campaign(s, 'draft')}/send/", "pusher", {})
    add("w push send scheduled", "POST", f"{c}{campaign(s, 'scheduled')}/send/", "admin", {})
    add("w push send sent", "POST", f"{c}{campaign(s, 'sent')}/send/", "pusher", {})
    add("w push send unknown", "POST", f"{c}{campaign(s, 'none')}/send/", "pusher", {})
    add("w push send learner", "POST", f"{c}{campaign(s, 'draft')}/send/", "plain", {})
    add("w push send anon", "POST", f"{c}{campaign(s, 'draft')}/send/", None, {})
    # the admin test push to the caller's own devices (it has none, and no push is configured)
    t, m = f"{PUSH}test/", mark(s)
    add("w push test default", "POST", t, "pusher", {})
    add("w push test custom", "POST", t, "pusher", {"title": f"{m} lf test", "body": f"{m} lf body", "route": "/tasks"})
    add("w push test bad route", "POST", t, "pusher", {"title": f"{m} lf test", "route": "not-a-path"})
    add("w push test title number", "POST", t, "pusher", {"title": 5})  # W2-NTF-10
    add("w push test form", "POST", t, "pusher", {"title": f"{m} lf form"}, form=True)
    # the beat probe's counter, set in the shared cache as the beat sets it, then gone
    add("w beat set", "GET", BEAT_PATH, before=lambda: redis(1, "SET", BEAT, str(40 + s)))
    add("w beat gone", "GET", BEAT_PATH, before=lambda: redis(1, "DEL", BEAT))
