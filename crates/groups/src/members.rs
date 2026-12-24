//! Joining and leaving an interest group as a learner
//! (`InterestGroupMembershipAPI`).
//!
//! Django routed both paths to one view, so `POST leave/` joined and
//! `DELETE join/` left; here only `POST join/` and `DELETE leave/` are
//! served, the crossed pairs answer 405 (W2-IGA-14). Django counted the
//! caller's groups and then inserted without a lock, so two joins at once
//! could pass the limit or link the caller twice; here the caller's user
//! row is locked around the count and the write (W2-IGA-13), and alter
//! 1.99's unique key on `(user_id, ig_id, assignment_type)` backs it.

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::time::{now_micros, whole_second};
use sqlx::{MySql, Transaction};

use crate::GroupsState;

/// The caller's account is suspended or gone.
pub use platform::db::NO_USER;

/// What a join did.
#[derive(Debug, PartialEq, Eq)]
pub enum Joined {
    /// Linked now.
    Now,
    /// Already an active learner.
    Already,
    /// At the limit for the caller's level.
    Full(u8),
    /// The caller's account is suspended or gone (the token check is cached).
    Gone,
}

/// The caller's learner link to `ig`: `(id, is_active)`.
async fn link(tx: &mut Transaction<'_, MySql>, user: &str, ig: &str) -> sqlx::Result<Option<(String, bool)>> {
    sqlx::query_as(
        "SELECT id, is_active FROM user_ig_link WHERE user_id = ? AND ig_id = ? AND assignment_type = 'LEARNER'
         ORDER BY id LIMIT 1",
    )
    .bind(user)
    .bind(ig)
    .fetch_optional(&mut **tx)
    .await
}

/// Links `user` to `ig` as a learner, within the limit of their level, and
/// starts the group at level 1 when they have no level in it. The campus
/// chapter join reuses it (wave 3).
///
/// # Errors
/// A failed query.
pub async fn join_in(tx: &mut Transaction<'_, MySql>, user: &str, ig: &str, max: u8) -> sqlx::Result<Joined> {
    if !platform::db::lock_user(tx, user).await?.is_active() {
        return Ok(Joined::Gone);
    }
    let existing = link(tx, user, ig).await?;
    if matches!(existing, Some((_, true))) {
        return Ok(Joined::Already);
    }
    let active: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_ig_link WHERE user_id = ? AND assignment_type = 'LEARNER' AND is_active = 1",
    )
    .bind(user)
    .fetch_one(&mut **tx)
    .await?;
    if active >= i64::from(max) {
        return Ok(Joined::Full(max));
    }
    match existing {
        Some((id, _)) => {
            sqlx::query("UPDATE user_ig_link SET is_active = 1, unassigned_at = NULL, assigned_by = ? WHERE id = ?")
                .bind(user)
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
        None => {
            sqlx::query(
                "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active, assigned_by)
                 VALUES (?, ?, ?, ?, ?, 'LEARNER', 1, ?)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(user)
            .bind(ig)
            .bind(user)
            .bind(now_micros())
            .bind(user)
            .execute(&mut **tx)
            .await?;
        }
    }
    let now = now_micros();
    sqlx::query(
        "INSERT INTO user_ig_lvl_link (id, user_id, ig_id, level_id, updated_by, updated_at, created_by, created_at)
         SELECT ?, ?, ?, lv.id, ?, ?, ?, ? FROM level lv
         WHERE lv.level_order = 1 AND NOT EXISTS (SELECT 1 FROM user_ig_lvl_link WHERE user_id = ? AND ig_id = ?)
         ORDER BY lv.id LIMIT 1",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user)
    .bind(ig)
    .bind(user)
    .bind(now)
    .bind(user)
    .bind(now)
    .bind(user)
    .bind(ig)
    .execute(&mut **tx)
    .await?;
    Ok(Joined::Now)
}

/// `POST ig/{pk}/join/`: the caller joins an active group.
pub async fn join(State(st): State<GroupsState>, user: AuthUser, Path(pk): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let active: Option<String> = sqlx::query_scalar("SELECT id FROM interest_group WHERE id = ? AND status = 'active'")
        .bind(&pk)
        .fetch_optional(pool)
        .await?;
    let Some(ig) = active else { return Err(ApiError::bad("Interest Group not found or inactive")) };
    let max = platform::ig_limits::for_user(pool, user.id()).await?;
    let mut tx = pool.begin().await?;
    let joined = join_in(&mut tx, user.id(), &ig, max).await?;
    tx.commit().await?;
    match joined {
        Joined::Already => Ok(envelope::ok_message("Already joined this Interest Group")),
        Joined::Full(max) => Err(ApiError::bad(format!("Cannot join more than {max} interest groups"))),
        Joined::Gone => Err(ApiError::bad(NO_USER)),
        Joined::Now => {
            st.core.django_cache.bump_ig_list().await;
            Ok(envelope::ok_message("Joined Interest Group successfully"))
        }
    }
}

/// `DELETE ig/{pk}/leave/`: the caller leaves a group (any status). The
/// link stays, inactive, stamped to the second as Django's clock gives it.
pub async fn leave(State(st): State<GroupsState>, user: AuthUser, Path(pk): Path<String>) -> ApiResult<Response> {
    let done = sqlx::query(
        "UPDATE user_ig_link SET is_active = 0, unassigned_at = ?
         WHERE id = (SELECT id FROM (SELECT id FROM user_ig_link WHERE user_id = ? AND ig_id = ?
                                     AND assignment_type = 'LEARNER' ORDER BY id LIMIT 1) AS first)
           AND is_active = 1",
    )
    .bind(whole_second(now_micros()))
    .bind(user.id())
    .bind(&pk)
    .execute(&st.core.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(envelope::ok_message("Already left this Interest Group"));
    }
    st.core.django_cache.bump_ig_list().await;
    Ok(envelope::ok_message("Left Interest Group successfully"))
}
