//! `GET members/{circle_id}/` (`LearningCircleMemberDetailsView.get`,
//! views:1085-1190): a circle's owner and accepted members with their karma
//! in the circle's interest group, for anyone.
//!
//! `ig_karma` sums every karma log on the group's tasks, approved or not,
//! as the cron's circle totals do (W4-LC-11, owner decision A-Q8). One
//! grouped query reads it for every member (W4-LC-14). Members are active
//! accounts (ADR 0012), each once, by karma and then by when they joined.
//! The owner is the earliest lead, else the creator (Django took any lead).

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::response::Response;
use platform::envelope::{self, ApiResult, Message};
use platform::sql::{Arg, fetch_in};
use serde::Serialize;

use crate::CirclesState;
use crate::access;
use crate::people;

/// The roster read.
pub const FETCHED: &str = "Learning Circle member details fetched successfully";

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    full_name: String,
    muid: String,
    is_leader: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct Member {
    id: String,
    full_name: String,
    profile_pic: Option<String>,
    muid: String,
    ig_karma: i64,
    is_leader: bool,
}

#[derive(Serialize)]
struct Owner {
    id: String,
    full_name: Option<String>,
    profile_pic: Option<String>,
    muid: Option<String>,
}

/// `GET members/{circle_id}/`.
pub async fn roster(State(st): State<CirclesState>, Path(circle_id): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let circle = access::circle(pool, &circle_id).await?;
    let sql = concat!(
        "SELECT u.id, u.full_name, u.muid, MAX(COALESCE(l.lead, 0)) = 1 AS is_leader FROM user_circle_link l ",
        "JOIN `user` u ON u.id = l.user_id WHERE l.circle_id = ? AND l.accepted = 1 AND ",
        platform::active_user!(),
        " GROUP BY u.id, u.full_name, u.muid ORDER BY MIN(l.accepted_at), u.id"
    );
    let rows: Vec<Row> = sqlx::query_as(sql).bind(&circle.id).fetch_all(pool).await?;
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let sql = "SELECT k.user_id, CAST(SUM(k.karma) AS SIGNED) FROM karma_activity_log k \
               JOIN task_list t ON t.id = k.task_id WHERE t.ig_id = ? AND k.user_id IN ({ids}) GROUP BY k.user_id";
    let karma: HashMap<String, i64> =
        fetch_in::<(String, i64), _>(pool, sql, &[Arg::Str(circle.ig_id.clone())], &ids).await?.into_iter().collect();
    let owner_id = rows.iter().find(|r| r.is_leader).map_or(circle.created_by.clone(), |r| r.id.clone());
    let mut all: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    all.push(owner_id.clone());
    let pictures = people::pictures(&st.core, &all).await;
    let owner = if let Some(r) = rows.iter().find(|r| r.id == owner_id) {
        Owner { id: r.id.clone(), full_name: Some(r.full_name.clone()), profile_pic: None, muid: Some(r.muid.clone()) }
    } else {
        let found: Option<(String, String)> = sqlx::query_as("SELECT full_name, muid FROM `user` WHERE id = ?")
            .bind(&owner_id)
            .fetch_optional(pool)
            .await?;
        let (full_name, muid) = found.unzip();
        Owner { id: owner_id.clone(), full_name, profile_pic: None, muid }
    };
    let owner = Owner { profile_pic: pictures.get(&owner.id).cloned().flatten(), ..owner };
    let members = ranked(
        rows.into_iter()
            .map(|r| Member {
                ig_karma: karma.get(&r.id).copied().unwrap_or(0),
                profile_pic: pictures.get(&r.id).cloned().flatten(),
                id: r.id,
                full_name: r.full_name,
                muid: r.muid,
                is_leader: r.is_leader,
            })
            .collect(),
    );
    Ok(envelope::ok_with(&Message::general(FETCHED), &serde_json::json!({"owner": owner, "members": members})))
}

/// Highest karma first; equal karma keeps the join order (Python's stable
/// `sorted(reverse=True)`).
fn ranked(mut members: Vec<Member>) -> Vec<Member> {
    members.sort_by_key(|m| std::cmp::Reverse(m.ig_karma));
    members
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, ig_karma: i64) -> Member {
        Member { id: id.into(), full_name: id.into(), profile_pic: None, muid: id.into(), ig_karma, is_leader: false }
    }

    #[test]
    fn members_rank_by_karma_and_keep_the_join_order_on_ties() {
        let out = ranked(vec![m("a", 1), m("b", 5), m("c", 1), m("d", 5)]);
        let ids: Vec<&str> = out.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["b", "d", "a", "c"]);
    }
}
