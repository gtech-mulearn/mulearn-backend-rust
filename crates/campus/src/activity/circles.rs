//! `GET learning-circles/` and `GET learning-circles/<circle_id>/members/`: Django's
//! `CampusLearningCirclesAPI` and `CampusLCMembersAPI` (`api/dashboard/campus/lc_views.py`,
//! `api/dashboard/learningcircle/services.py`).
//!
//! The circles are the college's (`learning_circle.org_id`). Each row's member count (distinct accepted
//! members), meeting count and last meeting come from one query, each counted over its own table (Django
//! counted them over the cross join of members and meetings, W3-CMP-13). A circle's members are its
//! accepted members, each once.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde::Serialize;
use sqlx::FromRow;

use super::people;
use crate::CampusState;
use crate::staff::{self, NoCollege};

/// The circle list: Django's sort map, the circle id as tiebreak and default order.
pub const CIRCLES: List<'static> = List {
    count_from: "FROM learning_circle c",
    select: "SELECT c.id, c.title, ig.name AS ig_name,
                    (SELECT COUNT(DISTINCT m.user_id) FROM user_circle_link m
                      WHERE m.circle_id = c.id AND m.accepted = 1) AS member_count,
                    (SELECT COUNT(*) FROM circle_meeting_log g WHERE g.circle_id = c.id) AS meeting_count,
                    (SELECT MAX(g.meet_time) FROM circle_meeting_log g WHERE g.circle_id = c.id) AS last_meeting_time
               FROM learning_circle c LEFT JOIN interest_group ig ON ig.id = c.ig_id",
    sort: SortMap(&[("name", &["c.title"]), ("member_count", &["member_count"])]),
    tiebreak: "c.id",
    default_order: "c.id",
};

#[derive(Debug, FromRow)]
struct Row {
    id: String,
    title: String,
    ig_name: Option<String>,
    member_count: i64,
    meeting_count: i64,
    last_meeting_time: Option<NaiveDateTime>,
}

/// One circle as the list answers it (`CampusLCListSerializer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    id: String,
    name: String,
    ig_name: Option<String>,
    member_count: i64,
    meeting_count: i64,
    last_meeting_time: Option<String>,
}

impl From<Row> for Item {
    fn from(r: Row) -> Self {
        Self {
            id: r.id,
            name: r.title,
            ig_name: r.ig_name,
            member_count: r.member_count,
            meeting_count: r.meeting_count,
            last_meeting_time: r.last_meeting_time.map(drf_datetime),
        }
    }
}

/// `GET learning-circles/`.
///
/// # Errors
/// The gate's refusal, or a failed query.
pub async fn list(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Context).await?;
    let mut w = Where::default();
    w.and("c.org_id = ?", [Arg::Str(org)]).search(&["c.title"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let page = CIRCLES.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let items: Vec<Item> = page.rows.into_iter().map(Item::from).collect();
    Ok(paged::respond(&items, &page.pagination))
}

/// The accepted members of circle `circle` of college `org`, as a term over `user u`.
///
/// ```
/// let w = campus::activity::circles::accepted("org", "lc");
/// assert!(w.sql().contains("ucl.circle_id = ? AND c.org_id = ? AND ucl.accepted = 1"));
/// assert_eq!(w.args().len(), 2);
/// ```
pub fn accepted(org: &str, circle: &str) -> Where {
    let mut w = Where::default();
    w.and(
        "u.id IN (SELECT ucl.user_id FROM user_circle_link ucl JOIN learning_circle c ON c.id = ucl.circle_id
                   WHERE ucl.circle_id = ? AND c.org_id = ? AND ucl.accepted = 1)",
        [Arg::Str(circle.to_owned()), Arg::Str(org.to_owned())],
    );
    w
}

/// `GET learning-circles/<circle_id>/members/`.
///
/// # Errors
/// The gate's refusal, or a failed query.
pub async fn members(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Context).await?;
    Ok(people(&st.core.pool, raw.as_deref(), accepted(&org, &circle_id)).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_circle_row_answers_its_title_as_name() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let row = Row {
            id: "lc".into(),
            title: "Rust".into(),
            ig_name: None,
            member_count: 2,
            meeting_count: 1,
            last_meeting_time: Some(t),
        };
        let item = serde_json::to_value(Item::from(row)).unwrap();
        assert_eq!(
            item,
            serde_json::json!({"id": "lc", "name": "Rust", "ig_name": null, "member_count": 2, "meeting_count": 1,
                               "last_meeting_time": "2026-01-05T10:00:00Z"})
        );
    }

    #[test]
    fn circles_sort_by_name_or_members_then_id() {
        assert_eq!(CIRCLES.order(Some("sortBy=-member_count")), "member_count DESC, c.id ASC");
        assert_eq!(CIRCLES.order(Some("sortBy=name")), "c.title ASC, c.id ASC");
        assert_eq!(CIRCLES.order(None), "c.id");
    }
}
