//! The caller's team and the team list (Django `team/team_views.py`
//! `InternTeamMembersAPI`, `InternTeamListAPI`).
//!
//! Members are current rows held through a verified Intern or Intern Lead
//! link (F-Q3, W4-INT-7), inside their tenure and not INACTIVE; `is_lead`
//! reads a verified Intern Lead link.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::media::Picture;
use platform::paged::List;
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use serde_json::{Value, json};

use crate::member::{self, HOLDS_LEAD_ROLE, HOLDS_MEMBER_ROLE};
use crate::{InternsState, access, refs};

const FROM: &str = "FROM user_intern_team_link m JOIN `user` u ON u.id = m.user_id";

/// One listed member.
#[derive(Debug, sqlx::FromRow)]
struct Member {
    user_id: String,
    full_name: Option<String>,
    muid: String,
    is_lead: bool,
}

/// The members filter for `team_id` on `today` (binds: team, today twice).
fn members_where(team_id: &str, today: chrono::NaiveDate) -> Where {
    let mut w = Where::default();
    w.and(
        format!(
            "m.team_id = ? AND m.is_current = 1 AND m.join_date <= ? AND m.end_date >= ? \
             AND m.intern_status <> 'INACTIVE' AND {HOLDS_MEMBER_ROLE}"
        ),
        [Arg::Str(team_id.to_owned()), Arg::Date(today), Arg::Date(today)],
    );
    w
}

/// `GET team/members/`: the caller's team and its working members.
pub async fn members(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let today = st.ist_today();
    let own = member::current(&mut *st.core.pool.acquire().await?, user.id()).await?;
    if let Some(error) = member::working_error(own.as_ref(), today) {
        return Err(ApiError::bad(error));
    }
    let Some(own) = own else { return Err(ApiError::bad(crate::model::NOT_ACTIVE)) };
    let mut w = members_where(&own.team_id, today);
    w.search(&["u.full_name", "u.muid"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let select = format!("SELECT m.user_id, u.full_name, u.muid, ({HOLDS_LEAD_ROLE}) AS is_lead {FROM}");
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SortMap(&[("full_name", &["u.full_name"])]),
        tiebreak: "m.id",
        default_order: "u.full_name, m.id",
    };
    let filter = w.sql();
    let team_ids = [own.team_id.as_str()];
    let (page, teams) = tokio::try_join!(
        list.fetch::<Member>(&st.core.pool, raw.as_deref(), &filter, w.args()),
        refs::teams(&st.core.pool, &team_ids),
    )?;
    let pictures = st.core.media.urls(Picture::Profile, page.rows.iter().map(|m| m.user_id.clone()).collect()).await;
    let data: Vec<Value> = page
        .rows
        .iter()
        .zip(pictures)
        .map(|(m, pic)| json!({"full_name": m.full_name, "muid": m.muid, "profile_pic": pic, "is_lead": m.is_lead}))
        .collect();
    let team = teams.get(&own.team_id).map(|t| json!({"id": t.id, "name": t.name, "code": t.code}));
    Ok(ok(&json!({"team": team, "data": data, "pagination": page.pagination})))
}

/// `GET teams/`: every active team as `{id, name, code}`, by name.
pub async fn teams(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::board(&st, &user).await?;
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT id, name, code FROM intern_teams WHERE is_active = 1 ORDER BY name, id")
            .fetch_all(&st.core.pool)
            .await?;
    let data: Vec<Value> =
        rows.into_iter().map(|(id, name, code)| json!({"id": id, "name": name, "code": code})).collect();
    Ok(ok(&data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn members_are_working_verified_rows_of_the_team() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let w = members_where("t", d);
        assert!(w.sql().starts_with("m.team_id = ? AND m.is_current = 1 AND m.join_date <= ? AND m.end_date >= ?"));
        assert!(w.sql().contains("<> 'INACTIVE'") && w.sql().contains("l.verified = 1"));
        assert_eq!(w.args().len(), 3);
    }
}
