//! `manage-interns/teams/` reads (Django `manage/teams/teams_views.py`
//! `InternTeamAPI.get`, `InternTeamSerializer`); the writes are [`write`].
//!
//! Members are current rows whose person holds Intern or Intern Lead
//! through a verified link (F-Q3); `leads` are the members holding Intern
//! Lead, by name, their pictures read in one batch.

pub mod write;

use std::collections::HashMap;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::media::Picture;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where, fetch_in};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::InternsState;
use crate::manage::Scope;
use crate::member::{HOLDS_LEAD_ROLE, HOLDS_MEMBER_ROLE};

/// No team with that id.
pub const NOT_FOUND: &str = "Team not found.";

/// The columns of [`Team`], with the member counts (`annotate_counts`).
fn select() -> String {
    format!(
        "SELECT t.id, t.name, t.code, t.description, t.is_active, t.deactivated_at, t.created_at, t.updated_at, \
         CAST((SELECT COUNT(*) FROM user_intern_team_link m WHERE m.team_id = t.id AND m.is_current = 1 \
         AND {HOLDS_MEMBER_ROLE}) AS SIGNED) AS member_count, \
         CAST((SELECT COUNT(*) FROM user_intern_team_link m WHERE m.team_id = t.id AND m.is_current = 1 \
         AND m.intern_status <> 'INACTIVE' AND {HOLDS_MEMBER_ROLE}) AS SIGNED) AS active_member_count \
         FROM intern_teams t"
    )
}

/// One team as `InternTeamSerializer` shows it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Team {
    id: String,
    name: String,
    code: String,
    description: Option<String>,
    is_active: bool,
    deactivated_at: Option<NaiveDateTime>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
    member_count: i64,
    active_member_count: i64,
}

/// `leads_by_team`: each team's Leads, by name, in one query.
async fn leads(st: &InternsState, team_ids: &[&str]) -> sqlx::Result<HashMap<String, Vec<Value>>> {
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    if team_ids.is_empty() {
        return Ok(out);
    }
    let sql = format!(
        "SELECT m.team_id, m.user_id, u.full_name, u.muid FROM user_intern_team_link m JOIN `user` u ON u.id = m.user_id \
         WHERE m.is_current = 1 AND {HOLDS_LEAD_ROLE} AND m.team_id IN ({{ids}}) ORDER BY u.full_name, m.id"
    );
    let rows: Vec<(String, String, Option<String>, String)> = fetch_in(&st.core.pool, &sql, &[], team_ids).await?;
    let pictures = st.core.media.urls(Picture::Profile, rows.iter().map(|r| r.1.clone()).collect()).await;
    for ((team, _, name, muid), pic) in rows.into_iter().zip(pictures) {
        out.entry(team).or_default().push(json!({"full_name": name, "muid": muid, "profile_pic": pic}));
    }
    Ok(out)
}

/// The teams as JSON, in order.
async fn render(st: &InternsState, teams: &[Team]) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<&str> = teams.iter().map(|t| t.id.as_str()).collect();
    let mut leads = leads(st, &ids).await?;
    Ok(teams
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "code": t.code,
                "description": t.description,
                "is_active": t.is_active,
                "deactivated_at": t.deactivated_at.map(drf_datetime),
                "member_count": t.member_count,
                "active_member_count": t.active_member_count,
                "leads": leads.remove(&t.id).unwrap_or_default(),
                "created_at": drf_datetime(t.created_at),
                "updated_at": drf_datetime(t.updated_at),
            })
        })
        .collect())
}

/// `serialize_team`: one team as JSON, or `None`.
///
/// # Errors
/// A failed query.
pub async fn one_json(st: &InternsState, conn: &mut MySqlConnection, team_id: &str) -> sqlx::Result<Option<Value>> {
    let sql = format!("{} WHERE t.id = ?", select());
    let team: Option<Team> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(team_id).fetch_optional(conn).await?;
    let Some(team) = team else { return Ok(None) };
    Ok(render(st, std::slice::from_ref(&team)).await?.pop())
}

/// `GET teams/`: Admins every active team (`include_inactive=true`: all),
/// a Lead their own; by name, searchable by name and code.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let mut w = Where::default();
    if scope.admin {
        let all = query_last(raw.as_deref(), "include_inactive")
            .is_some_and(|v| matches!(v.to_lowercase().as_str(), "true" | "1"));
        if !all {
            w.and("t.is_active = 1", []);
        }
    } else {
        w.and("t.id = ?", [Arg::Str(scope.team.clone().unwrap_or_default())]);
    }
    w.search(&["t.name", "t.code"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let select = select();
    let list = List {
        count_from: "FROM intern_teams t",
        select: &select,
        sort: SortMap(&[("name", &["t.name"]), ("code", &["t.code"]), ("created_at", &["t.created_at"])]),
        tiebreak: "t.id",
        default_order: "t.name, t.id",
    };
    let page = list.fetch::<Team>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data = render(&st, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET teams/{team_id}/`: Admins only.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(team_id): Path<String>) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    if !scope.admin {
        return Err(ApiError::bad("Only an admin can view a team by id. Use teams/ to see your own team."));
    }
    let mut conn = st.core.pool.acquire().await?;
    let team = one_json(&st, &mut conn, &team_id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    Ok(ok(&team))
}
