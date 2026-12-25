//! `GET dashboard/events/tasks/` (`EventTaskPublicListAPI`,
//! `public_views.py`): a page of the live tasks of the published or ongoing
//! events the caller may see (`get_active_events` under the one visibility
//! rule), as `TaskListPublicSerializer` shows them.
//!
//! - Deleted tasks are left out (W4-EVT-10), and the campus rule of
//!   `dashboard/task/list/` holds (W2-TSK-11).
//! - `completed` marks the tasks the caller has earned approved karma for
//!   (W4-EVT-10: Django always said `false`).
//! - Search and sort are Django's; without `sortBy` the page is in id
//!   order.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::Utc;
use events::rows::ACTIVE;
use events::visibility::{Viewer, condition};
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};

use crate::TasksState;
use crate::public::{FROM, Row, SELECT, base, completed, items};

const SEARCHED: [&str; 8] =
    ["t.hashtag", "t.title", "t.description", "t.karma", "c.name", "ty.title", "g.name", "ev.title"];

const SORT: SortMap = SortMap(&[
    ("hashtag", &["t.hashtag"]),
    ("title", &["t.title"]),
    ("karma", &["t.karma"]),
    ("type", &["ty.title"]),
    ("ig", &["g.name"]),
    ("created_at", &["t.created_at"]),
]);

/// The filter: live tasks of active events the viewer may see.
fn filter(viewer: &Viewer, now: chrono::NaiveDateTime) -> Where {
    let mut seen = Where::default();
    seen.and("e.id = t.event_id", []);
    seen.and(ACTIVE, [Arg::Time(now)]);
    condition(viewer, &mut seen);
    let mut w = base(viewer);
    w.and(format!("EXISTS (SELECT 1 FROM events e WHERE {})", seen.sql()), seen.args().iter().cloned());
    w
}

/// `GET dashboard/events/tasks/`.
pub async fn feed(State(st): State<TasksState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let raw = raw.as_deref();
    let viewer = Viewer::of(pool, Some(&user)).await?;
    let mut w = filter(&viewer, Utc::now().naive_utc());
    w.search(&SEARCHED, PageQuery::parse(raw).search.as_deref());
    let select = format!("{SELECT} {FROM}");
    let list = List { count_from: FROM, select: &select, sort: SORT, tiebreak: "t.id", default_order: "t.id ASC" };
    let page = list.fetch::<Row>(pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    let done = completed(pool, Some(user.id()), &ids).await?;
    Ok(paged::respond(&items(&page.rows, &done), &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_is_live_tasks_of_visible_active_events() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0)).unwrap_or_default();
        let w = filter(&Viewer::Anonymous, now);
        let sql = w.sql();
        assert!(sql.contains("t.active = 1 AND t.is_deleted = 0"), "{sql}");
        assert!(sql.contains("e.end_datetime >= ?") && sql.contains("e.id = t.event_id"), "{sql}");
        assert!(w.args().contains(&Arg::Time(now)));
    }
}
