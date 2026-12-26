"""The seed layer of the queue-served jobs: the accounts, devices, preferences, campaigns, meetings,
events, records and donations their messages name, applied unchanged to both copies.

Each scenario has its own people from the pool (seed.Layer), so a job's rows never mix:
- Discord: an account already holding the Discord id the next one links, and one account per answer
  of the fake (join refused, an id that is not a snowflake, a refused token, 204);
- activity push: two devices, quiet hours in a half-hour zone (W5-CEL-7), a muted category, no
  device, a dead and an over-quota token, a delivery already made under the key;
- campaigns: one due (with a dead token, no device and quiet hours in its audience), one later, a
  draft, and one left `sending` with no heartbeat for 30 minutes (W5-CEL-9);
- engagement: a meeting (two in the window for one circle), an event, a cancelled event, a streak, a
  comeback, engagement turned off, quiet hours and a spent daily cap. The zones that depend on the
  hour (the streak's evening, the comeback's nudge slot) and the streak's karma are written by
  `engagement_now`, right before the engagement job, so the run hour is the one they were made for.
Zones are fixed-offset `Etc/GMT±N`, picked so the person's local hour is the one the scenario needs.
"""

from __future__ import annotations

import base64
import json
import zlib
from datetime import datetime, timedelta
from zoneinfo import ZoneInfo

from . import db
from .seed import SYSTEM, Layer, q

HALF_HOUR_ZONES = ("Asia/Kolkata", "Asia/Tehran", "Asia/Kabul", "Asia/Yangon", "Australia/Darwin",
                   "Australia/Adelaide", "America/St_Johns", "Pacific/Marquesas")
PDF = b"%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n"


def zone_for(now: datetime, local_hour: int) -> str:
    """A fixed-offset zone in which `now` (UTC) reads `local_hour`."""
    offset = (local_hour - now.hour) % 24
    offset = offset - 24 if offset > 14 else offset
    return "Etc/GMT" if offset == 0 else f"Etc/GMT{'-' if offset > 0 else '+'}{abs(offset)}"


def half_hour_quiet(now: datetime) -> str:
    """A half-hour zone deep in its quiet hours (local 23:00 to 05:00), else a whole-hour one."""
    for name in HALF_HOUR_ZONES:
        local = now.replace(tzinfo=ZoneInfo("UTC")).astimezone(ZoneInfo(name))
        if local.hour >= 23 or local.hour < 5:
            return name
    return zone_for(now, 1)


def nudge_hour(user_id: str) -> int:
    """Django's policy.nudge_hour with the default 10-20 window."""
    return 10 + zlib.crc32(user_id.encode()) % 10


def snowflake(s: Layer) -> str:
    return str(s.rng.randint(10 ** 17, 10 ** 18))


def device(s: Layer, user: str, token: str, tz: str | None = None, seen: datetime | None = None) -> None:
    s.insert("user_push_device", user_id=user, token=token, platform="android", app_version="1.4.0", timezone=tz,
             is_active=True, failure_count=0, last_seen_at=seen or s.ago(1), created_at=s.ago(500),
             updated_at=s.ago(500))


def pref(s: Layer, user: str, tz: str, engagement: bool = True, muted: list | None = None) -> None:
    s.sql.append(f"INSERT INTO user_push_preference (user_id, push_enabled, engagement_enabled, muted_categories, "
                 f"quiet_start, quiet_end, timezone, updated_at) VALUES ({q(user)}, 1, {q(engagement)}, "
                 f"{q(json.dumps(muted or []))}, 22, 8, {q(tz)}, {q(s.ago(500))});")


def discord(s: Layer) -> None:
    holder, s.named["discord_id"] = s.person(), snowflake(s)
    s.sql.append(f"UPDATE `user` SET discord_id = {q(s.named['discord_id'])}, exist_in_guild = 1 "
                 f"WHERE id = {q(holder)};")
    s.named["discord_holder"] = holder
    for name, mode, ident in (("ok", "ok", s.named["discord_id"]), ("deny", "deny", snowflake(s)),
                              ("badid", "ok", "12ab"), ("me401", "me401", snowflake(s)),
                              ("ok204", "ok204", snowflake(s))):
        s.named[f"onboard_{name}"] = s.person()
        s.named[f"onboard_{name}_token"] = f"jp.{mode}.{ident}"


def activity(s: Layer) -> None:
    noon, quiet = zone_for(s.now, 12), half_hour_quiet(s.now)
    users = [s.person() for _ in range(6)]
    s.named.update({f"activity_{n}": u for n, u in enumerate(users, 1)})
    s.named["activity_key"] = f"JP_PARITY:{s.seed}"
    a1, a2, a3, a4, a5, a6 = users
    for user, tz in ((a1, noon), (a2, quiet), (a3, noon), (a5, noon), (a6, noon)):
        pref(s, user, tz, muted=["jp_cat"] if user == a3 else None)
    for user, token in ((a1, "ok-a1-1"), (a1, "ok-a1-2"), (a2, "ok-a2"), (a3, "ok-a3"), (a5, "dead-a5"),
                        (a5, "quota-a5"), (a6, "ok-a6")):
        device(s, user, f"{token}-{s.seed}")
    s.insert("push_delivery_log", user_id=a6, source="activity", kind="JP_PARITY", dedupe_key=s.named["activity_key"],
             status="sent", title="Parity", body="already sent", device_count=1, created_at=s.ago(2))


def campaigns(s: Layer) -> None:
    noon, quiet = zone_for(s.now, 12), zone_for(s.now, 23)
    p1, p2, p3, p4, p5 = (s.person() for _ in range(5))
    for user, tz, token in ((p1, noon, "ok-p1"), (p2, noon, "dead-p2"), (p4, quiet, "ok-p4"), (p5, noon, "ok-p5")):
        pref(s, user, tz)
        device(s, user, f"{token}-{s.seed}")
    muids = {u: m for u, m in db.rows(db.SOURCE, "SELECT id, muid FROM `user` WHERE id IN ("
                                                 + ", ".join(q(u) for u in (p1, p2, p3, p4, p5)) + ")")}
    plans = (("due", "scheduled", s.ago(0.03), s.ago(2), [p1, p2, p3, p4]),
             ("later", "scheduled", s.now + timedelta(days=1), s.ago(2), [p1]),
             ("draft", "draft", None, s.ago(2), [p1]),
             ("stalled", "sending", s.ago(1), s.ago(0.5), [p5]))
    for name, status, at, touched, people in plans:
        audience = json.dumps({"type": "muids", "ids": [muids[p] for p in people]})
        s.named[f"campaign_{name}"] = s.insert(
            "push_campaign", title=f"Parity campaign {name}", body="A campaign   for the parity <run> & more.",
            route="/jp/campaign", audience=audience, status=status, scheduled_at=at, respect_quiet_hours=True,
            target_count=len(people), sent_count=0, skipped_count=0, failed_count=0, created_by=SYSTEM,
            created_at=s.ago(3), updated_at=touched, sent_at=None)


def engagement(s: Layer) -> None:
    """The rows that do not depend on the run hour."""
    noon, quiet = zone_for(s.now, 12), zone_for(s.now, 23)
    people = {k: s.person() for k in ("meeting", "event", "cancelled", "streak", "comeback", "off", "quiet", "cap")}
    s.named.update({f"eng_{k}": u for k, u in people.items()})
    for key, user in people.items():
        seen = s.ago(24 * 8) if key == "comeback" else s.ago(1)
        device(s, user, f"ok-eng-{key}-{s.seed}", seen=seen)
        if key not in ("streak", "comeback"):
            pref(s, user, quiet if key == "quiet" else noon, engagement=key != "off")
    circle = db.rows(db.SOURCE, "SELECT id FROM learning_circle ORDER BY id")[s.seed % 3][0]
    for user in (people["meeting"], people["off"]):
        s.insert("user_circle_link", user_id=user, circle_id=circle, lead=0, is_invited=0, accepted=1,
                 accepted_at=s.ago(100), created_at=s.ago(100), assignment_type="LEARNER", is_active=1)
    for n, minutes in enumerate((80, 110)):
        s.named[f"meeting_{n}"] = s.insert(
            "circle_meeting_log", circle_id=circle, meet_code=f"JP{s.seed}{n}"[:6], title=f"Parity meetup {n} & co",
            description="parity", mode="online", is_report_needed=0, coord_x=0, coord_y=0, meet_place="",
            meet_time=s.now + timedelta(minutes=minutes), duration=60, is_report_submitted=0, is_approved=0,
            created_by=SYSTEM, created_at=s.ago(30), updated_at=s.ago(30), is_recurring=0)
    for name, status, hours in (("event", "published", 5), ("cancelled", "cancelled", 3)):
        s.named[f"event_{name}"] = s.insert(
            "events", title=f"Parity {name} event", name=f"Parity {name}", status=status, start_datetime=s.now
            + timedelta(hours=hours), end_datetime=s.now + timedelta(hours=hours + 2), organiser_type="admin",
            venue_type="online", event_type="meetup", event_scope="coder", created_by=SYSTEM, created_at=s.ago(900),
            updated_by=SYSTEM, updated_at=s.ago(900))
    for key, event in (("event", "event"), ("quiet", "event"), ("cap", "event"), ("cancelled", "cancelled")):
        s.insert("events_interest", event_id=s.named[f"event_{event}"], user_id=people[key], expressed_at=s.ago(50))
    s.insert("push_delivery_log", user_id=people["cap"], source="engagement", kind="ENGAGEMENT",
             dedupe_key="COMEBACK:3:parity", status="sent", title="Parity", body="nudged", device_count=1,
             created_at=s.ago(2), variant="COMEBACK:jp")
    rules = {"MEETING_SOON": ("{circle} meets soon", "{meeting} starts at {time}."),
             "EVENT_SOON": ("{event} is coming up", "It starts {when}."),
             "STREAK_RESCUE": ("Keep your {days}-day streak", "Day {days_plus_one} is one task away."),
             "COMEBACK": ("Your groups kept going", "{count} new tasks.")}
    for rule, (title, body) in rules.items():
        variant = {"key": "jp", "title": title, "body": body}
        if rule == "COMEBACK":
            variant["body_no_tasks"] = "It's been {days} days."
        s.sql.append(f"INSERT INTO push_config (`key`, value, updated_by, updated_at) VALUES ({q('rule:' + rule)}, "
                     f"{q(json.dumps({'variants': [variant]}))}, {q(SYSTEM)}, {q(s.ago(5))});")


def engagement_now(s: Layer, now: datetime) -> str:
    """The hour-bound engagement rows as of `now`: the streak's evening zone and karma, the comeback's
    nudge-slot zone. Applied to both copies right before the engagement job."""
    streak, comeback = s.named["eng_streak"], s.named["eng_comeback"]
    evening = zone_for(now, 19 if now.minute < 30 else 18)
    sql = [f"INSERT INTO user_push_preference (user_id, push_enabled, engagement_enabled, muted_categories, "
           f"quiet_start, quiet_end, timezone, updated_at) VALUES ({q(user)}, 1, 1, '[]', 22, 8, {q(tz)}, "
           f"{q(s.ago(500))});" for user, tz in ((streak, evening), (comeback, zone_for(now, nudge_hour(comeback))))]
    task = db.rows(db.SOURCE, "SELECT id FROM task_list ORDER BY id LIMIT 1")[0][0]
    local = now.replace(tzinfo=ZoneInfo("UTC")).astimezone(ZoneInfo(evening))
    for days in (1, 2, 3):
        day = (local - timedelta(days=days)).replace(hour=12, minute=0, second=0, microsecond=0)
        at = day.astimezone(ZoneInfo("UTC")).replace(tzinfo=None)
        sql.append(f"INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, updated_by, "
                   f"updated_at, created_by, created_at) VALUES ({q(s.id())}, {q(streak)}, 10, {q(task)}, 1, "
                   f"{q(SYSTEM)}, {q(at)}, {q(SYSTEM)}, {q(at)});")
    return "\n".join(["START TRANSACTION;", *sql, "COMMIT;"])


def records(s: Layer) -> None:
    """The poster record, a donation with its donor, and a karma voucher."""
    row = db.rows(db.SOURCE, "SELECT id, COALESCE(poster_thumbnail, '') FROM media_content WHERE deleted_at IS NULL "
                             "ORDER BY id LIMIT 1")[0]
    s.named["poster_record"], s.named["poster_old"] = row[0], row[1] or None
    donor_email = f"Parity.Donor{s.seed}@Example.test"
    donor = s.insert("donor", payment_id=f"pay_jp{s.seed}", payment_method="upi", amount=500.0, currency="INR",
                     name="Parity Donor", email=donor_email, created_by=SYSTEM, created_at=s.ago(1), is_organisation=0)
    s.named["donation"] = s.insert("donation", donor_id=donor, order_id=f"order_jp{s.seed}",
                                   payment_id=f"pay_jp{s.seed}", payment_method="upi", amount="500.00", currency="INR",
                                   donation_type="one-time", is_paid=1, created_at=s.ago(1),
                                   payment_status="COMPLETED")
    s.named["donor_email"] = donor_email
    s.named["receipt_pdf"] = base64.b64encode(PDF).decode()
    holder = s.person()
    task = db.rows(db.SOURCE, "SELECT id FROM task_list WHERE hashtag <> '' ORDER BY id LIMIT 1")[0][0]
    s.named["voucher_holder"] = holder
    s.named["voucher"] = s.insert("voucher_log", code=f"JPV{s.seed}{s.rng.randint(1000, 9999)}", user_id=holder,
                                  task_id=task, karma=50, week=None, month="December", claimed=0, updated_by=SYSTEM,
                                  updated_at=s.ago(1), created_by=SYSTEM, created_at=s.ago(1))


def layer(seed: int, now: datetime) -> Layer:
    """Seed `seed`'s statements for the queue-served jobs, as of `now` (UTC)."""
    s = Layer(seed, now)
    discord(s)
    activity(s)
    campaigns(s)
    engagement(s)
    records(s)
    return s
