"""What the event rules recompute from the Rust copy: the port's visibility rule, karma, the link rule, managers,
the responders of a collaborator invite and the paging of the event lists.

Each function follows one documented rule of the events README ("Visibility", "Writes, logs and notices") or of
the code it names, so a rule built on these checks Rust's answer against the data, not against Django's.
"""

from __future__ import annotations

from ..core import placeholders, sql
from ..wave3.rules_regions import page

COLLABS = ("collab_ig", "collab_campus", "collab_company", "collab_campus_ig")
# rows::ACTIVE, with the database's own clock (the copies store UTC).
ACTIVE = "e.deleted_at IS NULL AND e.status IN ('published', 'ongoing') AND e.end_datetime >= UTC_TIMESTAMP()"
# platform::held_link!("l") and responders::LINKED.
HELD = "l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL"
LINKED = "uol.verified = 1 AND (uol.is_alumni = 0 OR uol.is_alumni IS NULL)"
# access::MANAGES, its five `?` as %s.
MANAGES = """(e.created_by = %s
    OR EXISTS (SELECT 1 FROM events_connection mc WHERE mc.event_id = e.id AND mc.entity_type = 'co_owner'
               AND mc.entity_id = %s)
    OR (e.organiser_type = 'company' AND e.organiser_org_id IS NOT NULL AND (
        EXISTS (SELECT 1 FROM company c WHERE c.org_id = e.organiser_org_id AND c.status = 'verified'
                AND (c.company_user_id = %s OR EXISTS (SELECT 1 FROM company_admin_link cl WHERE cl.company_id = c.id
                     AND cl.user_id = %s AND cl.status = 'Accepted')))
        OR EXISTS (SELECT 1 FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
                   JOIN user_mentor um ON um.user_id = a.user_id AND um.is_active = 1
                   WHERE a.user_id = %s AND a.status = 'APPROVED' AND g.is_active = 1
                     AND g.scope_type = 'COMPANY_MENTOR' AND g.scope_id = e.organiser_org_id))))"""


def visible(uid: str | None, active_igs: bool = True) -> tuple[str, list[str]]:
    """visibility::condition as SQL on `e`: global events, campus and company events of a verified organisation
    link, IG events of an IG link, campus IG events of both. Rust counts only active IG links (W4-EVT-15);
    `active_igs=False` gives the same rule over every IG link."""
    if uid is None:
        return "e.scope = 'global'", []
    orgs = "(SELECT org_id FROM user_organization_link WHERE user_id = %s AND verified = 1)"
    igs = f"(SELECT ig_id FROM user_ig_link WHERE user_id = %s{' AND is_active = 1' if active_igs else ''})"
    term = (f"(e.scope = 'global' OR (e.scope IN ('campus', 'company') AND e.scope_org_id IN {orgs})"
            f" OR (e.scope = 'ig' AND e.scope_ig_id IN {igs})"
            f" OR (e.scope = 'campus_ig' AND e.scope_org_id IN {orgs} AND e.scope_ig_id IN {igs}))")
    return term, [uid] * 4


def karma(db: str, uid: str) -> int:
    """people::karma: the first wallet's karma, 0 without one."""
    rows = sql(db, "SELECT CAST(karma AS SIGNED) FROM wallet WHERE user_id = %s ORDER BY id LIMIT 1", uid)
    return int(rows[0][0]) if rows and rows[0][0] != "NULL" else 0


def registers(status: str, min_karma: str | None, points: int) -> bool:
    """Lister::shows_link: a published or ongoing event whose karma gate the viewer meets."""
    gate = 0 if min_karma in (None, "NULL") else int(min_karma)
    return status in ("published", "ongoing") and points >= gate


def is_admin(db: str, uid: str) -> bool:
    return bool(sql(db, """SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id
                           WHERE l.user_id = %s AND r.title = 'Admins' AND l.verified = 1 LIMIT 1""", uid))


def manages(db: str, uid: str, event_id: str) -> bool:
    return bool(sql(db, f"SELECT 1 FROM events e WHERE e.id = %s AND {MANAGES}", event_id, *[uid] * 5))


def facts(db: str, ids: list[str]) -> dict[str, dict]:
    """Status, karma gate, links and liveness of events, by id."""
    if not ids:
        return {}
    rows = sql(db, f"""SELECT e.id, e.status, IFNULL(e.min_karma, 'NULL'), IFNULL(e.venue_online_link, 'NULL'),
                              IFNULL(e.registration_url, 'NULL'), IF(e.deleted_at IS NULL, 'live', 'deleted')
                       FROM events e WHERE e.id IN ({placeholders(len(ids))})""", *ids)
    none = lambda v: None if v == "NULL" else v  # noqa: E731
    return {r[0]: {"status": r[1], "min_karma": none(r[2]), "online": none(r[3]), "registration": none(r[4]),
                   "live": r[5] == "live"} for r in rows}


def links_follow_rule(db: str, uid: str, items: list[dict], detail: bool = False) -> bool:
    """Every row shows its joining link (and, on the detail, its registration URL) exactly when the viewer
    registers for it (W4-EVT-17): the link is the stored one, else null."""
    known = facts(db, [i["id"] for i in items])
    points = karma(db, uid) if uid else 0
    for item in items:
        f = known.get(item["id"])
        if f is None:
            return False
        shown = registers(f["status"], f["min_karma"], points)
        if (item.get("venue") or {}).get("venue_online_link") != (f["online"] if shown else None):
            return False
        if detail and item.get("registration_url") != (f["registration"] if shown else None):
            return False
    return True


def holders(db: str, titles: list[str], org: str | None = None) -> set[str]:
    """responders::holders: users holding one of `titles` (casefolded) through a held role link, with a verified,
    non-alumni link to `org` when given."""
    join = f"JOIN user_organization_link uol ON uol.user_id = l.user_id AND uol.org_id = %s AND {LINKED}" if org else ""
    rows = sql(db, f"""SELECT DISTINCT l.user_id, r.title FROM user_role_link l JOIN role r ON r.id = l.role_id {join}
                       WHERE {HELD} AND r.title IN ({placeholders(len(titles))})""", *([org] if org else []), *titles)
    wanted = {t.casefold() for t in titles}
    return {u for u, t in rows if t.casefold() in wanted}


def company_people(db: str, org: str) -> set[str]:
    """notice::company_people: the verified company's owner and its accepted co-admins."""
    rows = sql(db, "SELECT id, company_user_id FROM company WHERE org_id = %s AND status = 'verified' ORDER BY id LIMIT 1",
               org)
    if not rows:
        return set()
    admins = sql(db, "SELECT user_id FROM company_admin_link WHERE company_id = %s AND status = 'Accepted'", rows[0][0])
    return {rows[0][1], *(a[0] for a in admins)}


def responders(db: str, kind: str, entity: str, campus: str | None) -> set[str]:
    """responders::responders (W4-EVT-14): who is told of, and may answer, an invite of `entity`."""
    code = lambda: sql(db, "SELECT code FROM interest_group WHERE id = %s", entity)  # noqa: E731
    if kind == "collab_campus":
        return holders(db, ["Campus Lead", "Lead Enabler"], entity)
    if kind == "collab_company":
        return company_people(db, entity)
    if kind == "collab_ig" and (c := code()):
        return holders(db, [f"{c[0][0]} IGLead"])
    if kind == "collab_campus_ig" and campus and (c := code()):
        return holders(db, [f"{c[0][0]} CampusIGLead"], campus)
    return set()


def pending_invites(db: str) -> list[list[str]]:
    """my-invites/'s scan: pending invites of live, not cancelled events, newest first: [id, kind, entity, campus]."""
    return sql(db, f"""SELECT ec.id, ec.entity_type, ec.entity_id, IFNULL(CASE WHEN e.organiser_type = 'campus'
                              THEN e.organiser_org_id WHEN e.organiser_type = 'campus_ig' OR e.scope IN ('campus',
                              'campus_ig') THEN e.scope_org_id END, 'NULL')
                       FROM events_connection ec JOIN events e ON e.id = ec.event_id
                       WHERE ec.invite_status = 'pending' AND ec.entity_type IN ({placeholders(len(COLLABS))})
                         AND e.deleted_at IS NULL AND e.status <> 'cancelled'
                       ORDER BY ec.created_at DESC, ec.id DESC""", *COLLABS)


def paged(db: str, where: str, args: list[str], order: str, q: dict[str, str]) -> tuple[list[str], dict]:
    """The ids of one page of `events e WHERE where ORDER BY order` and its `pagination` (platform::paged)."""
    ids = [r[0] for r in sql(db, f"SELECT e.id FROM events e WHERE {where} ORDER BY {order}", *args)]
    chunk, pagination = page([{"id": i} for i in ids], q)
    return [c["id"] for c in chunk], pagination


def count(db: str, where: str, args: list[str]) -> int:
    return int(sql(db, f"SELECT COUNT(*) FROM events e WHERE {where}", *args)[0][0])


def college(db: str, uid: str) -> str | None:
    """users::org_verify::campus_college: the newest verified College link."""
    rows = sql(db, """SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                      WHERE l.user_id = %s AND o.org_type = 'College' AND l.verified = 1
                      ORDER BY l.created_at DESC, l.id DESC LIMIT 1""", uid)
    return rows[0][0] if rows else None
