//! GET `activity/` (Django `MentorActivityListAPI`, mentor_views.py:289-361):
//! the sessions the caller created and the submissions they appraised,
//! newest first, one page at a time.
//!
//! Django loaded every row of both sources and paged in Python; here one
//! `UNION ALL` is counted, searched, sorted and cut in SQL.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::MentorsState;

/// Both sources, one row shape. Binds the user twice.
const FEED: &str = "FROM (\
     SELECT s.id, 'SESSION_CREATED' AS activity_type, s.title, s.description, s.created_at AS date, \
     CAST(s.status AS CHAR) AS status FROM mentorship_session s WHERE s.created_by = ? AND s.is_deleted = 0 \
     UNION ALL \
     SELECT k.id, 'TASK_APPRAISED', COALESCE(t.title, 'Unknown Task'), NULL, k.updated_at, \
     CASE WHEN k.appraiser_approved = 1 THEN 'Approved' WHEN k.appraiser_approved = 0 THEN 'Rejected' ELSE 'Pending' END \
     FROM karma_activity_log k LEFT JOIN task_list t ON t.id = k.task_id WHERE k.appraiser_approved_by = ?\
     ) x";

/// One feed row.
#[derive(sqlx::FromRow)]
struct Item {
    id: String,
    activity_type: String,
    title: String,
    description: Option<String>,
    date: NaiveDateTime,
    status: Option<String>,
}

/// GET `activity/`, for mentors (`mentor.workspace`) and Campus Leads and
/// Lead Enablers (`mentor.activity`).
///
/// # Errors
/// 403 for anyone else, or a failed query.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let perms = &st.core.permissions;
    if perms.require(&user, Permission::MentorWorkspace).await.is_err() {
        perms.require(&user, Permission::MentorActivity).await?;
    }
    let mut w = Where::default();
    w.search(&["x.title", "x.activity_type", "x.status"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let mut args = vec![Arg::Str(user.id().to_owned()), Arg::Str(user.id().to_owned())];
    args.extend(w.args().iter().cloned());
    let select = format!("SELECT x.* {FEED}");
    let list = List {
        count_from: FEED,
        select: &select,
        sort: SortMap(&[("date", &["x.date"])]),
        tiebreak: "x.id",
        default_order: "x.date DESC, x.id",
    };
    let page = list.fetch::<Item>(&st.core.pool, raw.as_deref(), &w.sql(), &args).await?;
    let data: Vec<Value> = page
        .rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "activity_type": r.activity_type,
                "title": r.title,
                "description": r.description,
                "date": drf_datetime(r.date),
                "status": r.status,
            })
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}
