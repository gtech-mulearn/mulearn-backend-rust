//! `transfer-ig-role/` (Django's `TransferIGRoleAPI` and `assign_ig_campus_lead`): the codes of the
//! college's active interest group chapters, and handing a chapter's lead seat to a current member.
//!
//! The seat is the role `"{code} CampusIGLead"` ([`groups::roles::of`], made when missing) and the chapter's
//! `lead_id`. Django also took inactive (deleted) chapters (W3-CMP-4), and deleted the seat's links of anyone
//! with any link to the college (see the confidential list); here the chapter must be active, its row is
//! locked, and only the college's own holder loses the seat ([`hand_over`]). Django also made the group's
//! member, IG lead and co-lead roles and two role directory entries on the way: those belong to the group's
//! activation (`groups`) and the execom directory no longer lists chapter seats, so only the seat's role is
//! made here.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::permission::Permission;
use platform::time::now_micros;
use serde_json::json;
use sqlx::{FromRow, MySqlConnection};

use super::grant::{Role, hand_over};
use super::transfer::{Transferred, locked_college, target};
use super::{MISSING, after, field};
use crate::CampusState;
use crate::college::own_college;

/// Django's 400 for a code that names no active chapter of the college.
pub const NO_CHAPTER: &str = "Interest Group chapter not found in your campus";
/// Django's success text.
pub const DONE: &str = "Assigned new IG Campus Lead successfully";

/// The codes of `college`'s active chapters, each once, in code order.
pub const CODES: &str = "SELECT DISTINCT ig.code FROM campus_ig_chapter c JOIN interest_group ig ON ig.id = c.ig_id \
     WHERE c.org_id = ? AND c.is_active = 1 ORDER BY ig.code";

/// `GET transfer-ig-role/`: `{ig_list: [codes]}`.
pub async fn codes(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CampusManage).await?;
    let college = own_college(&st, &user).await?;
    let codes: Vec<String> = sqlx::query_scalar(CODES).bind(&college).fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&json!({ "ig_list": codes })))
}

/// An active chapter of the college, with its group.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Chapter {
    /// `campus_ig_chapter.id`.
    pub id: String,
    /// Its group.
    pub ig_id: String,
    /// The group's code as stored.
    pub code: String,
    /// The group's name.
    pub name: String,
}

/// The chapter query: the college and the code bind (the collation compares the code); the chapter row
/// is locked.
pub const CHAPTER: &str = "SELECT c.id, ig.id AS ig_id, ig.code, ig.name FROM campus_ig_chapter c \
     JOIN interest_group ig ON ig.id = c.ig_id WHERE c.org_id = ? AND ig.code = ? AND c.is_active = 1 \
     ORDER BY c.id LIMIT 1 FOR UPDATE OF c";

/// The seat's role of `chapter`, made by `actor` when missing; a racing write that made it first is read.
///
/// # Errors
/// A failed query.
pub async fn seat_role(conn: &mut MySqlConnection, chapter: &Chapter, actor: &str) -> ApiResult<Role> {
    let [_, seat, _] = groups::roles::of(&chapter.name, &chapter.code);
    let id = match groups::roles::find_or_create(conn, &seat, actor).await {
        Ok((id, _)) => id,
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => {
            groups::roles::find_or_create(conn, &seat, actor).await?.0
        }
        Err(e) => return Err(e.into()),
    };
    Ok(Role { id, title: seat.title })
}

/// `POST transfer-ig-role/`.
pub async fn transfer(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CampusManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    if field(&body, "new_ig_muid").is_none() {
        return Err(ApiError::bad(MISSING));
    }
    let code = field(&body, "ig_code").ok_or_else(|| ApiError::bad(MISSING))?;
    let target = target(&st, &body, "new_ig_muid").await?;
    let mut tx = st.core.pool.begin().await?;
    let college = locked_college(&mut tx, user.id(), &target).await?;
    let chapter: Chapter = sqlx::query_as(CHAPTER)
        .bind(&college)
        .bind(&code)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::bad(NO_CHAPTER))?;
    let role = seat_role(&mut tx, &chapter, user.id()).await?;
    let handover = hand_over(&mut tx, &college, &role, &target, user.id()).await?;
    sqlx::query("UPDATE campus_ig_chapter SET lead_id = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&target)
        .bind(user.id())
        .bind(now_micros())
        .bind(&chapter.id)
        .execute(&mut *tx)
        .await?;
    let row = Transferred {
        actor: user.id(),
        target: &target,
        college: &college,
        ig: Some(&chapter.ig_id),
        role: &role,
        handover: &handover,
    };
    row.record(&mut tx).await?;
    tx.commit().await?;
    after(&st, &handover.changed(&target)).await;
    Ok(envelope::ok_message(DONE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_active_chapters_of_the_college_count() {
        for sql in [CODES, CHAPTER] {
            assert!(sql.contains("c.org_id = ?") && sql.contains("c.is_active = 1"), "{sql}");
        }
        assert!(CHAPTER.ends_with("FOR UPDATE OF c"));
        assert_eq!(CHAPTER.matches('?').count(), 2);
    }

    #[test]
    fn the_seat_is_the_groups_campus_lead_role() {
        let [_, seat, _] = groups::roles::of("Artificial Intelligence", "AI");
        assert_eq!(seat.title, "AI CampusIGLead");
        assert_eq!(seat.description, "Artificial Intelligence Interest Group Campus Lead");
        assert!(seat.execom);
    }
}
