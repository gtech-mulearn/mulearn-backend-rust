//! `GET list/` and `GET create/` (`LearningCircleView.get` without an id,
//! views:70-161; `LearningCircleListMinSerializer`, ser:204-254): the circle
//! catalogue for a login, newest first.
//!
//! Filters: `ig`; `status` `joined`, `pending` (a request or an invite
//! not yet answered) or `not_joined`; `search` in the title. Each card
//! shows up to four members, leads first, then the earliest accepted:
//! one windowed query for the whole page instead of every member of every
//! circle (W4-LC-14), and active accounts only (ADR 0012).

use std::collections::{HashMap, HashSet};

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where, fetch_in};
use serde::Serialize;

use crate::CirclesState;
use crate::people;

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    ig: String,
    title: String,
    org: Option<String>,
    total_members: i64,
    created_by: String,
}

/// One member shown on a card.
#[derive(Debug, Serialize)]
struct Preview {
    id: String,
    full_name: String,
    profile_pic: Option<String>,
}

#[derive(Serialize)]
struct Card {
    id: String,
    ig: String,
    title: String,
    org: Option<String>,
    total_members: i64,
    is_joined: bool,
    is_creator: bool,
    status: &'static str,
    member_info: Vec<Preview>,
}

/// The `status` filter's term for `user`, or none for another value.
///
/// ```
/// use circles::circles::list::status_term;
/// assert!(status_term("joined").unwrap().contains("l.accepted = 1"));
/// assert!(status_term("pending").unwrap().contains("l.accepted IS NULL"));
/// assert!(status_term("not_joined").unwrap().starts_with("lc.id NOT IN"));
/// assert_eq!(status_term("other"), None);
/// ```
pub fn status_term(status: &str) -> Option<&'static str> {
    Some(match status {
        "joined" => "lc.id IN (SELECT l.circle_id FROM user_circle_link l WHERE l.user_id = ? AND l.accepted = 1)",
        "pending" => "lc.id IN (SELECT l.circle_id FROM user_circle_link l WHERE l.user_id = ? AND l.accepted IS NULL)",
        "not_joined" => {
            "lc.id NOT IN (SELECT l.circle_id FROM user_circle_link l WHERE l.user_id = ? \
             AND (l.accepted = 1 OR l.accepted IS NULL))"
        }
        _ => return None,
    })
}

/// `GET list/` and `GET create/`.
pub async fn list(State(st): State<CirclesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let mut w = Where::default();
    if let Some(ig) = query_last(raw, "ig").filter(|v| !v.is_empty()) {
        w.and("lc.ig_id = ?", [Arg::Str(ig)]);
    }
    if let Some(term) = query_last(raw, "status").as_deref().and_then(status_term) {
        w.and(term, [Arg::Str(user.id().to_owned())]);
    }
    w.search(&["lc.title"], PageQuery::parse(raw).search.as_deref());
    let select = format!(
        "SELECT lc.id, ig.name AS ig, lc.title, o.title AS org, {} AS total_members, lc.created_by \
         FROM learning_circle lc JOIN interest_group ig ON ig.id = lc.ig_id LEFT JOIN organization o ON o.id = lc.org_id",
        super::MEMBERS
    );
    let list = List {
        count_from: "FROM learning_circle lc",
        select: &select,
        sort: SortMap(&[]),
        tiebreak: "lc.id",
        default_order: "lc.created_at DESC, lc.updated_at DESC, lc.id DESC",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    let me = [Arg::Str(user.id().to_owned())];
    let sql = "SELECT circle_id, accepted FROM user_circle_link WHERE user_id = ? \
               AND (accepted = 1 OR accepted IS NULL) AND circle_id IN ({ids})";
    let links: Vec<(String, Option<bool>)> = fetch_in(&st.core.pool, sql, &me, &ids).await?;
    let joined: HashSet<&str> = links.iter().filter(|l| l.1 == Some(true)).map(|l| l.0.as_str()).collect();
    let pending: HashSet<&str> = links.iter().filter(|l| l.1.is_none()).map(|l| l.0.as_str()).collect();
    let mut previews = previews(&st, &ids).await?;
    let data: Vec<Card> = page
        .rows
        .iter()
        .map(|r| {
            let is_joined = joined.contains(r.id.as_str());
            let status = if is_joined {
                "joined"
            } else if pending.contains(r.id.as_str()) {
                "pending"
            } else {
                "not_joined"
            };
            Card {
                id: r.id.clone(),
                ig: r.ig.clone(),
                title: r.title.clone(),
                org: r.org.clone(),
                total_members: r.total_members,
                is_joined,
                is_creator: r.created_by == user.id(),
                status,
                member_info: previews.remove(&r.id).unwrap_or_default(),
            }
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// Up to four members of each circle, by circle.
async fn previews(st: &CirclesState, circles: &[&str]) -> sqlx::Result<HashMap<String, Vec<Preview>>> {
    let sql = concat!(
        "SELECT x.circle_id, x.id, x.full_name FROM (SELECT l.circle_id, u.id, u.full_name, ROW_NUMBER() OVER ",
        "(PARTITION BY l.circle_id ORDER BY COALESCE(l.lead, 0) DESC, l.accepted_at, l.id) AS n ",
        "FROM user_circle_link l JOIN `user` u ON u.id = l.user_id WHERE l.accepted = 1 AND l.circle_id IN ({ids}) AND ",
        platform::active_user!(),
        ") x WHERE x.n <= 4 ORDER BY x.circle_id, x.n"
    );
    let rows: Vec<(String, String, String)> = fetch_in(&st.core.pool, sql, &[], circles).await?;
    let ids: Vec<String> = rows.iter().map(|r| r.1.clone()).collect();
    let pictures = people::pictures(&st.core, &ids).await;
    let mut out: HashMap<String, Vec<Preview>> = HashMap::new();
    for (circle, id, full_name) in rows {
        let profile_pic = pictures.get(&id).cloned().flatten();
        out.entry(circle).or_default().push(Preview { id, full_name, profile_pic });
    }
    Ok(out)
}
