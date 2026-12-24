//! `GET execom/search/?q=` (Django's `CampusUserSearchAPI`): the first [`LIMIT`] current members of the
//! caller's college whose name or μID contains `q` (case and accents folded, as the columns' collation
//! compares), by name. Django searched every non-alumni link to the college, verified or not (see the
//! confidential list); the members here are [`crate::manage::members::current`]. Pictures come in one batch.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::media::Picture;
use platform::pagination::query_last;
use serde_json::{Value, json};

use crate::CampusState;
use crate::manage::{members, staff_campus};

/// Django's 400 without a search text.
pub const NO_QUERY: &str = "Query parameter 'q' is required";
/// Rows answered.
pub const LIMIT: u32 = 20;

/// The search text of a raw query string: the last `q`, stripped; `None` when empty.
///
/// ```
/// use campus::manage::execom::search::text;
/// assert_eq!(text(Some("q=%20ann%20")).as_deref(), Some("ann"));
/// assert_eq!((text(Some("q=+")), text(None), text(Some("x=1"))), (None, None, None));
/// ```
pub fn text(raw: Option<&str>) -> Option<String> {
    query_last(raw, "q").map(|q| q.trim().to_owned()).filter(|q| !q.is_empty())
}

/// `GET execom/search/`: `{data: [{id, full_name, muid, profile_pic}]}`.
pub async fn search(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let college = staff_campus(&st, &user).await?;
    let q = text(raw.as_deref()).ok_or_else(|| ApiError::bad(NO_QUERY))?;
    let mut w = members::current(&college);
    w.search(&["u.full_name", "u.muid"], Some(&q));
    let sql = format!(
        "SELECT u.id, u.full_name, u.muid FROM `user` u WHERE {} ORDER BY u.full_name, u.id LIMIT {LIMIT}",
        w.sql()
    );
    let rows: Vec<(String, String, String)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
            .fetch_all(&st.core.pool)
            .await?;
    let pictures = st.core.media.urls(Picture::Profile, rows.iter().map(|r| r.0.clone()).collect()).await;
    let data: Vec<Value> = rows
        .into_iter()
        .zip(pictures)
        .map(|((id, full_name, muid), pic)| json!({"id": id, "full_name": full_name, "muid": muid, "profile_pic": pic}))
        .collect();
    Ok(envelope::ok(&json!({ "data": data })))
}
