//! A user's standing on every active rule: `eligible/` and `progress/` for
//! the caller, `simulate/{muid}/` and `debug/{muid}/{achievement_id}/` for
//! achievement managers.
//!
//! An achievement the user holds is skipped by `eligible/` and marked
//! "Already claimed" by `progress/`; admin grants no rule covers follow the
//! rules (`Manually granted`).

use std::collections::HashSet;

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::permission::Permission;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::AchievementsState;
use crate::engine::{Outcome, evaluate};
use crate::facts::{Needs, active_rules, load, rule_of};

/// Refusal of an unknown μID.
pub const NO_USER: &str = "User not found";

/// Users Django's default manager returns (`u` is `user`).
pub const ACTIVE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL";

/// The achievements `user` holds.
///
/// # Errors
/// A failed query.
pub async fn held(conn: &mut MySqlConnection, user: &str) -> sqlx::Result<HashSet<String>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT achievement_id FROM user_achievements_log WHERE user_id = ?")
        .bind(user)
        .fetch_all(conn)
        .await?;
    Ok(ids.into_iter().collect())
}

/// Pending admin grants of `user` for achievements outside `skip`.
async fn grants(conn: &mut MySqlConnection, user: &str, skip: &HashSet<String>) -> sqlx::Result<Vec<Outcome>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT g.achievement_id, a.name FROM achievement_eligibility_grant g JOIN achievement a ON a.id = g.achievement_id
         WHERE g.user_id = ? AND g.status = 'pending' ORDER BY g.achievement_id",
    )
    .bind(user)
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().filter(|(id, _)| !skip.contains(id)).map(|(id, name)| Outcome::granted(id, name)).collect())
}

/// Every active rule judged for `user` (held ones marked), then the
/// grants no rule covers. With `only_open`, held achievements are skipped
/// and only eligible ones kept (`eligible/`).
///
/// # Errors
/// A failed query.
pub async fn standing(conn: &mut MySqlConnection, user: &str, only_open: bool) -> sqlx::Result<Vec<Outcome>> {
    let holds = held(&mut *conn, user).await?;
    let rules = active_rules(&mut *conn).await?;
    let open: Vec<_> = rules.iter().filter(|r| !only_open || !holds.contains(&r.achievement_id)).collect();
    let facts = load(&mut *conn, user, &Needs::of(open.iter().map(|r| r.rule_type.as_str()))).await?;
    let mut out = Vec::with_capacity(open.len());
    for rule in open {
        let mut outcome = evaluate(rule, &facts);
        if holds.contains(&rule.achievement_id) {
            outcome.claimed = true;
            "Already claimed".clone_into(&mut outcome.reason);
        }
        if !only_open || outcome.eligible {
            out.push(outcome);
        }
    }
    let mut skip = holds;
    skip.extend(rules.into_iter().map(|r| r.achievement_id));
    out.extend(grants(conn, user, &skip).await?);
    Ok(out)
}

/// `{achievement_id, achievement_name, eligible, [claimed,] reason, progress}`.
pub fn shown(o: &Outcome, with_claimed: bool) -> Value {
    let mut v =
        json!({"achievement_id": o.achievement_id, "achievement_name": o.achievement_name, "eligible": o.eligible});
    if with_claimed {
        v["claimed"] = json!(o.claimed);
    }
    v["reason"] = json!(o.reason);
    v["progress"] = o.progress.clone();
    v
}

async fn listed(st: &AchievementsState, user: &str, only_open: bool) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let rows = standing(&mut conn, user, only_open).await?;
    Ok(envelope::ok(&rows.iter().map(|o| shown(o, !only_open)).collect::<Vec<_>>()))
}

/// `GET achievement/eligible/`.
pub async fn eligible(State(st): State<AchievementsState>, user: AuthUser) -> ApiResult<Response> {
    listed(&st, user.id(), true).await
}

/// `GET achievement/progress/`.
pub async fn progress(State(st): State<AchievementsState>, user: AuthUser) -> ApiResult<Response> {
    listed(&st, user.id(), false).await
}

/// The id of the user with μID `muid`; suspended users are unknown, as
/// Django's `User.objects` hides them.
///
/// # Errors
/// 400 [`NO_USER`], or a failed query.
pub async fn user_of(conn: &mut MySqlConnection, muid: &str) -> ApiResult<String> {
    let id: Option<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT id FROM `user` u WHERE muid = ? AND {ACTIVE} LIMIT 1")))
            .bind(muid)
            .fetch_optional(conn)
            .await?;
    id.ok_or_else(|| ApiError::bad(NO_USER))
}

/// `GET achievement/simulate/{muid}/`.
pub async fn simulate(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path(muid): Path<String>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let target = user_of(&mut *st.core.pool.acquire().await?, &muid).await?;
    listed(&st, &target, false).await
}

/// `GET achievement/debug/{muid}/{achievement_id}/`: the newest active
/// rule judged, and the aggregate rows of the user.
pub async fn debug(
    State(st): State<AchievementsState>,
    user: AuthUser,
    Path((muid, achievement)): Path<(String, String)>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AchievementManage).await?;
    let mut conn = st.core.pool.acquire().await?;
    let target = user_of(&mut conn, &muid).await?;
    let Some(rule) = rule_of(&mut conn, &achievement).await? else {
        return Err(ApiError::bad("No active rule found for this achievement"));
    };
    let facts = load(&mut conn, &target, &Needs::of([rule.rule_type.as_str()])).await?;
    let o = evaluate(&rule, &facts);
    let ig_karma: Vec<(String, Option<i32>, Option<i32>)> =
        sqlx::query_as("SELECT ig_id, total_karma, task_count FROM user_ig_karma WHERE user_id = ? ORDER BY ig_id")
            .bind(&target)
            .fetch_all(&mut *conn)
            .await?;
    let streaks: Vec<(String, Option<i32>, Option<i32>)> = sqlx::query_as(
        "SELECT streak_type, current_streak, longest_streak FROM user_streak WHERE user_id = ? ORDER BY streak_type",
    )
    .bind(&target)
    .fetch_all(&mut *conn)
    .await?;
    let skills: Vec<(String, Option<i32>, Option<i32>)> = sqlx::query_as(
        "SELECT skill_id, completed_task_count, total_karma FROM user_skill_progress WHERE user_id = ? ORDER BY skill_id",
    )
    .bind(&target)
    .fetch_all(&mut *conn)
    .await?;
    Ok(envelope::ok(&json!({
        "evaluation": shown(&o, false),
        "user_data": {
            "ig_karma": ig_karma.iter().map(|(i, k, n)| json!({"ig_id": i, "total_karma": k, "task_count": n}))
                .collect::<Vec<_>>(),
            "streaks": streaks.iter().map(|(t, c, l)| json!({"streak_type": t, "current_streak": c, "longest_streak": l}))
                .collect::<Vec<_>>(),
            "skill_progress": skills.iter()
                .map(|(s, c, k)| json!({"skill_id": s, "completed_task_count": c, "total_karma": k}))
                .collect::<Vec<_>>(),
        },
    })))
}
