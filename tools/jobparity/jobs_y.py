"""The queue-served jobs compared, in the order both copies run them, with the message each is sent
(Django's `delay()` arguments) and the tables each writes.

`follow` names the tasks a job queues for itself that run as part of it (a worker serving the queue
runs them too). A job with `rust_only` has no Django task: its check reads what the Rust side sent
and answers the problems found. `before` returns SQL applied to both copies right before the job.
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import Callable

from .seed import Layer
from .seed_y import PDF

T = "mu_celery.task."
P = "mu_celery.push_tasks."
PUSH_TABLES = ("push_delivery_log", "user_push_device", "push_campaign")
# Each task's parameters in Python's order, with the defaults of the optional ones: positional and
# keyword arguments of queued calls are bound to these names before they are compared.
PARAMS = {
    T + "send_email": (("context", "subject", "address", "attachment"), {"attachment": None}),
    T + "onboard_user": (("access_token", "user_id"), {}),
    P + "send_activity_push": (("notif_type", "category", "user_ids", "title", "body", "route", "dedupe_key", "data",
                                "variant"), {"data": None, "variant": None}),
    P + "engagement_chunk": (("user_ids", "now_iso"), {}),
    P + "send_campaign_chunk": (("campaign_id", "after"), {}),
    "mu_celery.media_content_tasks.fetch_and_attach_poster": (("record_id", "url", "subdir", "field", "old_path"),
                                                              {"field": "poster_thumbnail", "old_path": None}),
}


@dataclass(frozen=True)
class Job:
    key: str
    task: str
    kwargs: dict
    tables: tuple[str, ...] = ()
    follow: tuple[str, ...] = ()
    before: Callable[[], str] | None = None
    rust_only: Callable[[list, list], list] | None = None


def bind(task: str, args: list, kwargs: dict) -> dict:
    """A queued call's arguments by name (unknown tasks keep their raw form)."""
    names, defaults = PARAMS.get(task, ((), {}))
    if not names:
        return {"args": args, "kwargs": kwargs}
    return {**defaults, **dict(zip(names, args)), **kwargs}


def mail_ctx(email: str, **more) -> dict:
    return {"email": email, **more}


def one_mail(to: str, subject: str, attachment: tuple[str, str, int | None] | None, body_type: str):
    """A check: exactly one mail, to `to`, with `subject`, one `body_type` body and the attachment
    (name, type, size or None for any size)."""
    def check(mail: list, http: list) -> list:
        problems = [f"a call reached the fakes: {c['kind']} {c['path']}" for c in http]
        if len(mail) != 1:
            return problems + [f"{len(mail)} mails, not one"]
        m = mail[0]
        if m["rcpt"] != [to] or m["subject"] != subject:
            problems.append(f"to {m['rcpt']} subject {m['subject']!r}")
        bodies = [p for p in m["parts"] if not p["filename"]]
        files = [p for p in m["parts"] if p["filename"]]
        if [p["type"] for p in bodies] != [body_type] or not bodies[0].get("text"):
            problems.append(f"bodies {[p['type'] for p in bodies]}")
        want = [] if attachment is None else [attachment]
        got = [(f["filename"], f["type"], f["size"] if want and want[0][2] is not None else None) for f in files]
        if got != want:
            problems.append(f"attachments {got}, not {want}")
        return problems
    return check


def no_mail(mail: list, http: list) -> list:
    return [f"{len(mail)} mails, not none"] * bool(mail) + [f"{len(http)} calls"] * bool(http)


def card_name(full_name: str) -> str:
    """The voucher card's file name (voucher.rs: control characters and / \\ " removed)."""
    return re.sub(r'[\x00-\x1f\x7f/\\"]', "", full_name) + ".png"


def jobs(s: Layer, before_engagement: Callable[[], str], holder: tuple[str, str]) -> list[Job]:
    """The jobs of seed layer `s`; `holder` is the voucher holder's (full name, email)."""
    n = s.named
    mails = [
        ("registration", ["user_registration.html"], mail_ctx(f"jp.reg{s.seed}@example.test",
                                                              full_name="Anu <b>Varghese</b> & co", muid="anu@mulearn",
                                                              role="Student")),
        ("referral", ["user_referral.html"], mail_ctx(f"jp.ref{s.seed}@example.test", full_name="sREE raJ o'neil",
                                                      muid="sree@mulearn")),
        ("mucoin", ["mucoin.html"], mail_ctx(f"jp.coin{s.seed}@example.test", full_name="lakshmi n", muid="lak@mulearn",
                                             invite_code="JP-INV-1")),
        ("forgot", ["forgot_password.html"], mail_ctx(f"jp.fp{s.seed}@example.test", token="tok-123")),
        ("mentor", ["mentor_verification.html"], mail_ctx(f"jp.men{s.seed}@example.test", full_name="Meera",
                                                          role_title="Mentor")),
        ("kkem_ok", ["KKEM", "integration_successful.html"], mail_ctx(f"jp.k1{s.seed}@example.test", full_name="Kiran",
                                                                     muid="kiran@mulearn")),
        ("kkem_verify", ["KKEM", "verify_integration.html"], mail_ctx(f"jp.k2{s.seed}@example.test", full_name="Kiran",
                                                                     muid="kiran@mulearn", token="kk-tok")),
        ("off_list", ["base_mail.html"], mail_ctx(f"jp.base{s.seed}@example.test")),
    ]
    out = [Job(f"mail_{k}", T + "send_email", {"context": c, "subject": f"Parity {k} ✓", "address": a})
           for k, a, c in mails]
    for k in ("ok", "deny", "badid", "me401", "ok204"):
        out.append(Job(f"onboard_{k}", T + "onboard_user",
                       {"access_token": n[f"onboard_{k}_token"], "user_id": n[f"onboard_{k}"]}, ("user",)))
    users = [n[f"activity_{i}"] for i in range(1, 7)]
    out.append(Job("activity", P + "send_activity_push", {
        "notif_type": "JP_PARITY", "category": "jp_cat", "user_ids": users + users[:1],
        "title": "Parity  <b>news</b> &   more", "body": "Long body. " * 30, "route": "/jp/route",
        "dedupe_key": n["activity_key"], "data": {"entity": "x1", "count": 3, "none": None}, "variant": "JP_PARITY:v1"},
        PUSH_TABLES))
    out.append(Job("campaigns", P + "dispatch_due_campaigns", {}, PUSH_TABLES, follow=(P + "send_campaign_chunk",)))
    out.append(Job("engagement", P + "run_engagement", {}, PUSH_TABLES, follow=(P + "engagement_chunk",),
                   before=before_engagement))
    out.append(Job("poster", "mu_celery.media_content_tasks.fetch_and_attach_poster", {
        "record_id": n["poster_record"], "url": "http://127.0.0.1:8199/dj/img/poster.png", "subdir": "posters",
        "field": "poster_thumbnail", "old_path": n["poster_old"]}, ("media_content",)))
    receipt = {"donation_id": n["donation"], "kind": "one-time", "email": n["donor_email"],
               "invoice_number": "MUL20261226120000", "invoice_pdf": n["receipt_pdf"]}
    out.append(Job("receipt", "mulearn_rs.donate.send_receipt_mail", receipt, rust_only=one_mail(
        n["donor_email"], "Thank You for Your Donation to µLearn!",
        ("Mulearn_Donation_Receipt.pdf", "application/pdf", len(PDF)), "text/html")))
    out.append(Job("receipt_other", "mulearn_rs.donate.send_receipt_mail",
                   {**receipt, "email": f"someone.else{s.seed}@example.test"}, rust_only=no_mail))
    out.append(Job("voucher", "mulearn_rs.vouchers.send_voucher_mail", {"voucher_id": n["voucher"], "kind": "create"},
                   rust_only=one_mail(holder[1], "Congratulations on earning Karma points!",
                                      (card_name(holder[0]), "image/png", None), "text/plain")))
    return out
