"""People: the lead roles and their holders, a mentor by grant only, extra organization links,
coupons and the app version settings. These sections run first, in this order."""

from __future__ import annotations

import datetime as dt

from .constants import APP_SETTINGS, COUPONS, DUP_COLLEGE_CODE, GRANT_ONLY_REASON, LEAD_ROLES, NEW_IG
from .context import Context
from .generator import SYSTEM_ID


def roles(ctx: Context) -> dict[str, list[dict]]:
    """The LEAD_ROLES and NEW_IG's member role, with verified, active holders; one holder leads two
    groups, and one unverified and one inactive link grant nothing. Returns the holders by title."""
    g, now = ctx.g, ctx.now
    new_roles = {title: g.uid() for title, _ in LEAD_ROLES}
    new_roles[NEW_IG[0]] = g.uid()
    g.insert("role", ["id", "title", "description", "updated_by", "updated_at", "created_by", "created_at",
                      "is_execom_role"],
             [(rid, t, f"{t} Interest Group Member" if t == NEW_IG[0] else None, *ctx.audit, False)
              for t, rid in new_roles.items()])

    rl_rows = []

    def give(u: dict, title: str, verified: bool = True, is_active: bool = True) -> None:
        rl_rows.append((g.uid(), u["id"], new_roles[title], verified, SYSTEM_ID, now, None, is_active, False))

    holders: dict[str, list[dict]] = {}
    for title, k in LEAD_ROLES:
        holders[title] = [ctx.take(ctx.only_college if "CampusIGLead" in title else None) for _ in range(k)]
        for u in holders[title]:
            give(u, title)
    give(holders["AI IGLead"][2], "CLOUD IGLead")      # one person leading two groups
    give(ctx.take(), "IG Lead", verified=False)        # unverified link: grants nothing
    give(ctx.take(), "AI IGLead", is_active=False)     # inactive link: grants nothing
    g.insert("user_role_link", ["id", "user_id", "role_id", "verified", "created_by", "created_at", "ig_id",
                                "is_active", "is_primary"], rl_rows)
    return holders


def mentor_by_grant(ctx: Context) -> dict:
    """A user with an approved application and an active AI grant but no Mentor role: the dashboard
    calendar treats such a grant as "mentor" on its own. Returns that user."""
    g, now = ctx.g, ctx.now
    grant_only = ctx.take()
    um_id, app_id = g.uid(), g.uid()
    g.insert("user_mentor", ["id", "user_id", "updated_by", "updated_at", "created_by", "created_at", "mentor_tier",
                             "status", "is_active"],
             [(um_id, grant_only["id"], *ctx.audit, "IG_MENTOR", "verified", True)])
    g.insert("mentor_application", ["id", "user_id", "mentor_tier", "status", "reason", "created_by_id",
                                    "updated_by_id", "created_at", "updated_at"],
             [(app_id, grant_only["id"], "IG_MENTOR", "APPROVED", GRANT_ONLY_REASON, SYSTEM_ID, SYSTEM_ID, now,
               now)])
    g.insert("mentor_scope_grant", ["id", "mentor_id", "scope_type", "scope_id", "is_active", "granted_by",
                                    "granted_at", "application_id"],
             [(g.uid(), um_id, "IG_MENTOR", ctx.ig["AI"], True, ctx.admin, now, app_id)])
    return grant_only


def organization_links(ctx: Context) -> None:
    """Two links from one user to the DUP_COLLEGE_CODE college (verified and not), and an alumni
    link to a second college for some students."""
    g, now = ctx.g, ctx.now
    uol_cols = ["id", "user_id", "org_id", "department_id", "graduation_year", "verified", "is_alumni",
                "created_by", "created_at"]
    dup_user = ctx.take(lambda u: not ctx.links[u["id"]])
    dup_org = ctx.org_by_code[DUP_COLLEGE_CODE]
    uol_rows = [(g.uid(), dup_user["id"], dup_org, None, "2027", True, False, SYSTEM_ID, now - dt.timedelta(days=40)),
                (g.uid(), dup_user["id"], dup_org, None, "2027", False, False, SYSTEM_ID, now - dt.timedelta(days=2))]
    with_college = [u for u in ctx.students if u["id"] not in ctx.used
                    and any(ctx.org_type[link["org_id"]] == "College" for link in ctx.links[u["id"]])]
    for u in g.rng.sample(with_college, min(len(with_college), max(5, ctx.n_users // 300))):
        own = [link["org_id"] for link in ctx.links[u["id"]]]
        other = g.rng.choice([c for c in ctx.colleges if c not in own])
        uol_rows.append((g.uid(), u["id"], other, None, str(g.rng.randint(2015, 2023)), True, True, SYSTEM_ID,
                         g.at(-700, -30)))
    g.insert("user_organization_link", uol_cols, uol_rows)


def coupons_and_settings(ctx: Context) -> None:
    """One fixture user per COUPONS code, and the APP_SETTINGS rows."""
    g, now = ctx.g, ctx.now
    coupon_users = [ctx.take() for _ in COUPONS]
    g.insert("user_coupon_link", ["id", "user_id", "coupon", "type", "created_by", "created_at"],
             [(g.uid(), u["id"], code, kind, SYSTEM_ID, now) for u, (code, kind) in zip(coupon_users, COUPONS)])
    g.insert("system_setting", ["key", "value", "updated_at", "created_at"],
             [(k, v, now, now) for k, v in APP_SETTINGS])
