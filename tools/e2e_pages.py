"""The dashboard's pages for the browser crawl: every route in its app folder, dynamic segments filled from the database.

    python3 tools/e2e_pages.py --dashboard ../mulearn-dashboard --db mu_test_e2e_ui --out e2e/.auth/pages.json

A route comes from each `page.tsx` under `src/app` (route groups such as `(dashboard)` dropped). A dynamic segment
(`[id]`, `[muid]`, …) is filled with a real row of the browser runs' database: a busy campus, a live interest
group, an approved event, a public profile. A route whose rows do not exist on this database is listed with
`skipped` and the reason, so the report shows it instead of silently leaving it out.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from e2e_personas import SAFE_DB, run_sql  # noqa: E402

# Route template -> SQL giving one row of values, in the order of the template's segments.
SAMPLES = {
    "/dashboard/campus/[id]": "SELECT o.id FROM organization o JOIN user_organization_link l ON l.org_id = o.id "
                              "WHERE o.org_type = 'College' GROUP BY o.id ORDER BY COUNT(*) DESC, o.id LIMIT 1",
    "/dashboard/company/jobs/[jobId]": "SELECT id FROM company_jobs WHERE is_deleted = 0 ORDER BY created_at DESC LIMIT 1",
    "/dashboard/company/jobs/[jobId]/edit": "SELECT id FROM company_jobs WHERE is_deleted = 0 ORDER BY created_at DESC LIMIT 1",
    "/dashboard/edit-ig/[id]": "SELECT id FROM interest_group ORDER BY name LIMIT 1",
    "/dashboard/events/[id]": "SELECT id FROM events ORDER BY start_datetime DESC LIMIT 1",
    "/dashboard/interest-groups/[id]": "SELECT id FROM interest_group ORDER BY name LIMIT 1",
    "/dashboard/interest-groups/[id]/learning-circles": "SELECT ig_id FROM learning_circle GROUP BY ig_id "
                                                         "ORDER BY COUNT(*) DESC, ig_id LIMIT 1",
    "/dashboard/learning-circle/[id]": "SELECT circle_id FROM user_circle_link GROUP BY circle_id "
                                       "ORDER BY COUNT(*) DESC, circle_id LIMIT 1",
    "/dashboard/learning-circle/[id]/meeting/[meet_id]": "SELECT circle_id, id FROM circle_meeting_log "
                                                         "ORDER BY meet_time DESC LIMIT 1",
    "/dashboard/manage-events/[id]": "SELECT id FROM events ORDER BY start_datetime DESC LIMIT 1",
    "/dashboard/manage-problem-statements/[id]": "SELECT id FROM problem_statement ORDER BY created_at DESC LIMIT 1",
    "/dashboard/mujourney/[muid]": "SELECT u.muid FROM user_lvl_link l JOIN `user` u ON u.id = l.user_id "
                                   "WHERE u.suspended_at IS NULL ORDER BY u.muid LIMIT 1",
    "/dashboard/problem-statements/[idOrSlug]": "SELECT id FROM problem_statement ORDER BY created_at DESC LIMIT 1",
    "/dashboard/url-shortener/[id]/analytics": "SELECT id FROM url_shortener ORDER BY created_at DESC LIMIT 1",
    "/profile/[muid]": "SELECT u.muid FROM user_lvl_link l JOIN `user` u ON u.id = l.user_id "
                       "WHERE u.suspended_at IS NULL ORDER BY u.muid LIMIT 1",
}
SEGMENT = re.compile(r"\[[^\]]+\]")


def route_of(page: Path, app: Path) -> str:
    """The URL path of a page.tsx: folders under app/, route groups dropped.

    >>> route_of(Path("/a/src/app/(dashboard)/dashboard/events/[id]/page.tsx"), Path("/a/src/app"))
    '/dashboard/events/[id]'
    >>> route_of(Path("/a/src/app/page.tsx"), Path("/a/src/app"))
    '/'
    """
    parts = [p for p in page.parent.relative_to(app).parts if not (p.startswith("(") and p.endswith(")"))]
    return "/" + "/".join(parts)


def fill(template: str, values: list[str]) -> str:
    """The template with its segments replaced in order.

    >>> fill("/c/[id]/m/[meet_id]", ["1", "2"])
    '/c/1/m/2'
    """
    it = iter(values)
    return SEGMENT.sub(lambda _: next(it), template)


def pages(dashboard: Path, db: str) -> list[dict]:
    app = dashboard / "src" / "app"
    out = []
    for route in sorted({route_of(p, app) for p in app.rglob("page.tsx")}):
        if not SEGMENT.search(route):
            out.append({"route": route, "url": route})
            continue
        query = SAMPLES.get(route)
        rows = run_sql(db, query) if query else []
        if rows and all(rows[0]) and len(rows[0]) == len(SEGMENT.findall(route)):
            out.append({"route": route, "url": fill(route, rows[0])})
        else:
            out.append({"route": route, "skipped": "no sample query" if not query else "no row on this database"})
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--dashboard", default=str(HERE.parents[1] / "mulearn-dashboard"))
    ap.add_argument("--db", default="mu_test_e2e_ui")
    ap.add_argument("--out", default=str(HERE.parent / "e2e" / ".auth" / "pages.json"))
    args = ap.parse_args()
    if not SAFE_DB.match(args.db):
        raise SystemExit(f"refusing {args.db}: mu_test* copies only")
    found = pages(Path(args.dashboard), args.db)
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(found, indent=1))
    print(f"{len(found)} pages, {sum('skipped' in p for p in found)} skipped -> {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
