//! `GET top100/leaderboard/` (`top100_view.py::Leaderboard`): the TOP100
//! programme board. Everyone with an approved proposal
//! (`#thc-realworld-problem-proposal`), ranked by the approved karma of
//! their `TOP100` tasks, as
//! `[{id, full_name, profile_pic, total_karma, org, dis, state, time_}]`.
//! Cached 10 minutes.
//!
//! - `org`, `dis`, `state` come from the user's first College, School or
//!   Company link (its district, zone and state); without one, `org` is the
//!   first Community link and `dis`/`state` the user's own.
//! - `total_karma` is a float (`1200.0`), as DRF writes MySQL's decimal sum.
//! - `time_` is the newest of those logs, as Python's `isoformat()` of a
//!   naive datetime.
//! - Ties end on the newest log, then the user id (W1-B17).
//!
//! Django's query picked a non-aggregated column per user, which MySQL
//! refuses under `ONLY_FULL_GROUP_BY`, the default mode (W1-B18). Here each
//! user's first link is chosen by link id.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::envelope::{self, ApiError, ApiResult};
use platform::media::{MediaStore, Picture};
use platform::time::py_isoformat;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::SiteState;

/// The proposal every listed user has had approved.
pub const PROPOSAL: &str = "#thc-realworld-problem-proposal";

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    full_name: String,
    total_karma: Option<i64>,
    org: Option<String>,
    dis: Option<String>,
    state: Option<String>,
    time_: Option<NaiveDateTime>,
}

const SQL: &str = "
SELECT u.id, u.full_name, t.total_karma,
       COALESCE(org.title, comm.title) AS org,
       COALESCE(org.dis, d.name) AS dis,
       COALESCE(org.state, s.name) AS state,
       t.time_
FROM (
    SELECT k.user_id, CAST(SUM(k.karma) AS SIGNED) AS total_karma, MAX(k.created_at) AS time_
    FROM karma_activity_log k JOIN task_list tl ON tl.id = k.task_id
    WHERE tl.event = 'TOP100' AND k.appraiser_approved = 1
      AND k.user_id IN (SELECT p.user_id FROM karma_activity_log p JOIN task_list pt ON pt.id = p.task_id
                        WHERE pt.hashtag = ? AND p.appraiser_approved = 1)
    GROUP BY k.user_id
) t
JOIN `user` u ON u.id = t.user_id
LEFT JOIN (
    SELECT l.user_id, o.title, od.name AS dis, os.name AS state
    FROM user_organization_link l
    JOIN organization o ON o.id = l.org_id
    LEFT JOIN district od ON od.id = o.district_id
    LEFT JOIN zone oz ON oz.id = od.zone_id
    LEFT JOIN state os ON os.id = oz.state_id
    WHERE l.id IN (SELECT MIN(fl.id) FROM user_organization_link fl JOIN organization fo ON fo.id = fl.org_id
                   WHERE fo.org_type IN ('College', 'School', 'Company') GROUP BY fl.user_id)
) org ON org.user_id = u.id
LEFT JOIN (
    SELECT l.user_id, o.title
    FROM user_organization_link l JOIN organization o ON o.id = l.org_id
    WHERE l.id IN (SELECT MIN(fl.id) FROM user_organization_link fl JOIN organization fo ON fo.id = fl.org_id
                   WHERE fo.org_type = 'Community' GROUP BY fl.user_id)
) comm ON comm.user_id = u.id
LEFT JOIN district d ON d.id = u.district_id
LEFT JOIN zone z ON z.id = d.zone_id
LEFT JOIN state s ON s.id = z.state_id
ORDER BY t.total_karma DESC, t.time_, u.id";

#[allow(clippy::cast_precision_loss)] // karma sums stay far below 2^53
fn item(r: &Row, pic: Option<&str>) -> Value {
    json!({
        "id": r.id,
        "full_name": r.full_name,
        "profile_pic": pic,
        "total_karma": r.total_karma.map(|k| k as f64),
        "org": r.org,
        "dis": r.dis,
        "state": r.state,
        "time_": r.time_.map(py_isoformat),
    })
}

async fn build(pool: MySqlPool, media: MediaStore) -> Result<Bytes, ApiError> {
    let rows: Vec<Row> = sqlx::query_as(SQL).bind(PROPOSAL).fetch_all(&pool).await?;
    let pics = media.urls(Picture::Profile, rows.iter().map(|r| r.id.clone()).collect()).await;
    let out: Vec<Value> = rows.iter().zip(&pics).map(|(r, p)| item(r, p.as_deref())).collect();
    envelope::success_bytes(&out).map_err(ApiError::internal)
}

/// `GET top100/leaderboard/`.
pub async fn leaderboard(State(st): State<SiteState>) -> ApiResult<Response> {
    let (pool, media) = (st.core.pool.clone(), st.core.media.clone());
    let bytes = st
        .programme
        .try_get_with((), async move { build(pool, media).await })
        .await
        .map_err(|e: Arc<ApiError>| ApiError::internal(anyhow::anyhow!("top100 board: {e}")))?;
    Ok(envelope::json_bytes(StatusCode::OK, bytes))
}
