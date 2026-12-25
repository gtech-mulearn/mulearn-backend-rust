//! `GET dashboard/events/meta/collaboration-targets/`
//! (`CollaborationTargetsAPI`, `meta_views.py`): up to 20 IGs, campus IGs,
//! colleges and companies matching `search`, of one `type` or all.
//! `campus_id` narrows campus IGs to those with an active chapter there.
//! Each list is by name (W4-EVT-12; Django left them unordered).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult, Message};
use platform::pagination::query_last;
use platform::sql::{Arg, Where};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::meta::ig_options;
use super::organizer::IgRow;
use crate::EventsState;

/// Up to 20 IGs matching the search, only those with an active chapter at
/// `campus` when given.
async fn igs(conn: &mut MySqlConnection, search: &str, campus: Option<&str>) -> sqlx::Result<Vec<IgRow>> {
    let mut w = Where::default();
    w.search(&["ig.name"], Some(search).filter(|s| !s.is_empty()));
    if let Some(campus) = campus {
        w.and(
            "EXISTS (SELECT 1 FROM campus_ig_chapter c WHERE c.ig_id = ig.id AND c.org_id = ? AND c.is_active = 1)",
            [Arg::Str(campus.to_owned())],
        );
    }
    let sql = format!(
        "SELECT ig.id, ig.name, ig.code FROM interest_group ig WHERE {} ORDER BY ig.name, ig.id LIMIT 20",
        w.sql()
    );
    let args = w.args().to_vec();
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_all(conn).await
}

/// Up to 20 organisations of `org_type` matching the search.
async fn orgs(conn: &mut MySqlConnection, org_type: &str, search: &str) -> sqlx::Result<Vec<Value>> {
    let mut w = Where::default();
    w.and("o.org_type = ?", [Arg::Str(org_type.to_owned())]);
    w.search(&["o.title"], Some(search).filter(|s| !s.is_empty()));
    let sql = format!(
        "SELECT o.id, o.title, o.org_type FROM organization o WHERE {} ORDER BY o.title, o.id LIMIT 20",
        w.sql()
    );
    let args = w.args().to_vec();
    let rows: Vec<(String, String, String)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_all(conn).await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, org_type)| json!({ "id": id, "title": title, "org_type": org_type }))
        .collect())
}

/// `GET dashboard/events/meta/collaboration-targets/`.
pub async fn targets(State(st): State<EventsState>, _user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let param = |key| query_last(raw, key).map(|v| v.trim().to_owned()).unwrap_or_default();
    let (search, kind, campus) = (param("search"), param("type"), param("campus_id"));
    let wants = |k: &str| kind.is_empty() || kind == k;
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let mut out = json!({ "ig": [], "campus": [], "company": [], "campus_ig": [] });
    if wants("ig") {
        out["ig"] = ig_options(core, &igs(&mut conn, &search, None).await?).await?.into();
    }
    if wants("campus_ig") {
        let at = Some(campus.as_str()).filter(|c| !c.is_empty());
        out["campus_ig"] = ig_options(core, &igs(&mut conn, &search, at).await?).await?.into();
    }
    if wants("campus") {
        out["campus"] = orgs(&mut conn, "College", &search).await?.into();
    }
    if wants("company") {
        out["company"] = orgs(&mut conn, "Company", &search).await?.into();
    }
    Ok(envelope::ok_with(&Message::general("Collaboration targets retrieved."), &out))
}
