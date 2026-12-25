//! `GET user-circles/` (`UserCircleListAPI.get`, views:1228-1270;
//! `UserCircleListSerializer`, ser:737-758): the caller's circles, the
//! latest joined first, searched by title, with every circle's member
//! count read in the page query.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde::Serialize;

use crate::CirclesState;
use crate::circles::MEMBERS;

#[derive(sqlx::FromRow)]
struct Row {
    circle_id: String,
    title: String,
    ig: String,
    org: Option<String>,
    is_lead: Option<bool>,
    total_members: i64,
    accepted_at: Option<NaiveDateTime>,
}

#[derive(Serialize)]
struct Mine {
    circle_id: String,
    title: String,
    ig: String,
    org: Option<String>,
    is_lead: Option<bool>,
    total_members: i64,
    joined_at: Option<String>,
}

/// `GET user-circles/`.
pub async fn mine(State(st): State<CirclesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.and("l.user_id = ? AND l.accepted = 1", [Arg::Str(user.id().to_owned())]);
    w.search(&["lc.title"], PageQuery::parse(raw).search.as_deref());
    let select = format!(
        "SELECT l.circle_id, lc.title, ig.name AS ig, o.title AS org, l.lead AS is_lead, {MEMBERS} AS total_members, \
         l.accepted_at FROM user_circle_link l JOIN learning_circle lc ON lc.id = l.circle_id \
         JOIN interest_group ig ON ig.id = lc.ig_id LEFT JOIN organization o ON o.id = lc.org_id"
    );
    let list = List {
        count_from: "FROM user_circle_link l JOIN learning_circle lc ON lc.id = l.circle_id",
        select: &select,
        sort: SortMap(&[]),
        tiebreak: "l.id",
        default_order: "l.accepted_at DESC, l.id DESC",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Mine> = page
        .rows
        .into_iter()
        .map(|r| Mine {
            circle_id: r.circle_id,
            title: r.title,
            ig: r.ig,
            org: r.org,
            is_lead: r.is_lead,
            total_members: r.total_members,
            joined_at: r.accepted_at.map(drf_datetime),
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}
