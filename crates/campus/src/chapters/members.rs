//! `POST ig-chapters/<chapter_id>/join/` and `DELETE ig-chapters/<chapter_id>/leave/`: Django's
//! `CampusIGChapterJoinAPI` and `CampusIGChapterLeaveAPI` (`api/dashboard/campus/ig_views.py`).
//!
//! The caller's campus is their newest verified College link (owner default Q-B1; Django took any verified
//! College link, unordered). A join goes through the `groups` crate's join ([`groups::members::join_in`],
//! W3-CMP-6): the group must be active, the caller's level caps how many groups they learn in
//! ([`platform::ig_limits`]), their row is locked around the count and the write, and the group starts
//! at level 1. Django did none of these. A leave needs an active chapter (W3-CMP-4; Django let members
//! leave through a deleted one). Both refresh the cached group lists.

use axum::extract::{Path, State};
use axum::response::Response;
use groups::members::{Joined, NO_USER, join_in};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::time::{now_micros, whole_second};

use crate::CampusState;
use crate::staff;

/// No active chapter has that id (join).
pub const NO_ACTIVE_CHAPTER: &str = "Campus IG Chapter not found or inactive";
/// No active chapter has that id (leave).
pub const NO_CHAPTER: &str = "Campus IG Chapter not found";
/// The caller has no verified College link.
pub const NOT_VERIFIED: &str = "You must be a verified college member to join a Campus IG Chapter";
/// The chapter is another college's (join).
pub const OTHER_CAMPUS_JOIN: &str = "You can only join an IG Chapter from your own campus";
/// The chapter is another college's, or the caller has no verified College link (leave).
pub const OTHER_CAMPUS_LEAVE: &str = "You can only leave an IG Chapter from your own campus";
/// The caller already learns in the group.
pub const ALREADY: &str = "You are already a member of this Interest Group";
/// The caller does not learn in the group.
pub const NOT_LEARNING: &str = "You are not an active member of this Interest Group";
/// The group is not active (the `groups` crate's text).
pub const GROUP_CLOSED: &str = "Interest Group not found or inactive";
/// Django's answer to a join.
pub const JOINED: &str = "Successfully joined the Campus IG Chapter";
/// Django's answer to a leave.
pub const LEFT: &str = "Successfully left the Campus IG Chapter";

/// Whether the caller's college is `org` (ids are compared without case, as MySQL compares them).
fn same(college: Option<&str>, org: &str) -> bool {
    college.is_some_and(|c| c.eq_ignore_ascii_case(org))
}

/// `POST ig-chapters/<chapter_id>/join/`.
///
/// # Errors
/// One of the texts above, the groups cap, or a failed query.
pub async fn join(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(chapter_id): Path<String>,
) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let chapter: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT c.org_id, c.ig_id, ig.status = 'active' FROM campus_ig_chapter c
           JOIN interest_group ig ON ig.id = c.ig_id WHERE c.id = ? AND c.is_active = 1",
    )
    .bind(&chapter_id)
    .fetch_optional(pool)
    .await?;
    let Some((org, ig, open)) = chapter else { return Err(ApiError::bad(NO_ACTIVE_CHAPTER)) };
    let college = staff::college(pool, user.id()).await?;
    if college.is_none() {
        return Err(ApiError::bad(NOT_VERIFIED));
    }
    if !same(college.as_deref(), &org) {
        return Err(ApiError::bad(OTHER_CAMPUS_JOIN));
    }
    if !open {
        return Err(ApiError::bad(GROUP_CLOSED));
    }
    let max = platform::ig_limits::for_user(pool, user.id()).await?;
    let mut tx = pool.begin().await?;
    let joined = join_in(&mut tx, user.id(), &ig, max).await?;
    tx.commit().await?;
    match joined {
        Joined::Now => {
            st.core.django_cache.bump_ig_list().await;
            Ok(envelope::ok_message(JOINED))
        }
        Joined::Already => Err(ApiError::bad(ALREADY)),
        Joined::Full(max) => Err(ApiError::bad(format!("Cannot join more than {max} interest groups"))),
        Joined::Gone => Err(ApiError::bad(NO_USER)),
    }
}

/// `DELETE ig-chapters/<chapter_id>/leave/`: the caller's learner link stays, inactive, stamped to the
/// second.
///
/// # Errors
/// One of the texts above, or a failed query.
pub async fn leave(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(chapter_id): Path<String>,
) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let chapter: Option<(String, String)> =
        sqlx::query_as("SELECT org_id, ig_id FROM campus_ig_chapter WHERE id = ? AND is_active = 1")
            .bind(&chapter_id)
            .fetch_optional(pool)
            .await?;
    let Some((org, ig)) = chapter else { return Err(ApiError::bad(NO_CHAPTER)) };
    if !same(staff::college(pool, user.id()).await?.as_deref(), &org) {
        return Err(ApiError::bad(OTHER_CAMPUS_LEAVE));
    }
    let done = sqlx::query(
        "UPDATE user_ig_link SET is_active = 0, unassigned_at = ?
          WHERE user_id = ? AND ig_id = ? AND assignment_type = 'LEARNER' AND is_active = 1",
    )
    .bind(whole_second(now_micros()))
    .bind(user.id())
    .bind(&ig)
    .execute(pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::bad(NOT_LEARNING));
    }
    st.core.django_cache.bump_ig_list().await;
    Ok(envelope::ok_message(LEFT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_campus_must_be_the_callers() {
        assert!(same(Some("ABC-1"), "abc-1"));
        assert!(!same(Some("abc-2"), "abc-1"));
        assert!(!same(None, "abc-1"));
    }
}
