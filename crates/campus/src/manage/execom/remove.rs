//! `DELETE execom/<member_id>/` (Django's `CampusExecomAPI.delete`; `member_id` is a role link id): takes an
//! execom role away from a current member of the caller's college.
//!
//! Django deleted any role link of anyone with any link to the college, alumni included, and guarded only
//! the caller's own Campus Lead link (see the confidential list). Here, owner default B-Q4: the link must be
//! an execom-flagged role's, its holder a current member ([`crate::manage::members::current`]); the Campus
//! Lead and the Lead Enabler change through their transfers only (B-Q2); a `RoleType` title other than
//! Enabler is never removed here. Removing a chapter seat clears that seat on the college's active chapter
//! when its holder sits in it, as Django did. Each removal is audited (`CAMPUS_ROLE_REMOVE`) and announced to
//! Discord after commit (W3-CMP-7).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::time::now_micros;
use serde_json::json;
use sqlx::{FromRow, MySqlConnection};

use super::titles::{Kind, Seat, kind, seat};
use crate::CampusState;
use crate::manage::grant::delete_links;
use crate::manage::{after, manager_campus, members};

/// Django's 400 for an unknown link id.
pub const NO_LINK: &str = "Role link not found";
/// Django's 400 for a link that is not this college's to remove.
pub const NOT_HERE: &str = "Role link not found or not part of this campus";
/// Django's 400 for the caller's own Campus Lead link.
pub const OWN_LEAD: &str = "Cannot remove your own Campus Lead role. Use transfer-lead-role instead.";
/// The 400 for another member's Campus Lead link (B-Q2).
pub const LEAD_HERE: &str = "Campus Lead can't be removed here. Use transfer-lead-role instead.";
/// The 400 for a Lead Enabler link (B-Q2).
pub const ENABLER_HERE: &str = "Lead Enabler can't be removed here. Use transfer-enabler-role instead.";
/// Django's success text.
pub const DONE: &str = "Role removed successfully";

/// A role link with its role, locked.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Link {
    /// `user_role_link.id`.
    pub id: String,
    /// Its holder.
    pub user_id: String,
    /// The role's title.
    pub title: String,
    /// The role's `is_execom_role`.
    pub execom: bool,
}

/// What may not be removed here, for a link of `holder` with `title` and execom flag `execom`, asked by
/// `caller`; `None` when it may go.
///
/// ```
/// use campus::manage::execom::remove::{ENABLER_HERE, LEAD_HERE, NOT_HERE, OWN_LEAD, refusal};
/// assert_eq!(refusal("me", "me", "Campus Lead", true), Some(OWN_LEAD));
/// assert_eq!(refusal("me", "you", "campus lead", true), Some(LEAD_HERE));
/// assert_eq!(refusal("me", "you", "Lead Enabler", true), Some(ENABLER_HERE));
/// assert_eq!(refusal("me", "you", "Treasurer", false), Some(NOT_HERE));
/// assert_eq!(refusal("me", "you", "Admins", true), Some(NOT_HERE));
/// assert_eq!(refusal("me", "you", "Treasurer", true), None);
/// assert_eq!(refusal("me", "you", "Enabler", true), None);
/// assert_eq!(refusal("me", "me", "WEB CampusIGLead", true), None);
/// ```
pub fn refusal(caller: &str, holder: &str, title: &str, execom: bool) -> Option<&'static str> {
    match kind(title) {
        Kind::CampusLead if caller == holder => Some(OWN_LEAD),
        Kind::CampusLead => Some(LEAD_HERE),
        Kind::LeadEnabler => Some(ENABLER_HERE),
        Kind::Enabler if execom => None,
        Kind::Other if execom && !groups::roles::is_fixed(&super::titles::collapse(title)) => None,
        Kind::Enabler | Kind::Other => Some(NOT_HERE),
    }
}

/// Clears `seat` on `college`'s active chapter of group `code` when `holder` sits in it, as `actor`.
///
/// # Errors
/// A failed query.
pub async fn clear_seat(
    conn: &mut MySqlConnection,
    college: &str,
    code: &str,
    seat: Seat,
    holder: &str,
    actor: &str,
) -> sqlx::Result<u64> {
    let column = seat.column();
    let sql = format!(
        "UPDATE campus_ig_chapter c JOIN interest_group ig ON ig.id = c.ig_id SET c.{column} = NULL, \
         c.updated_by = ?, c.updated_at = ? WHERE c.org_id = ? AND ig.code = ? AND c.is_active = 1 AND c.{column} = ?"
    );
    let done = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(actor)
        .bind(now_micros())
        .bind(college)
        .bind(code)
        .bind(holder)
        .execute(conn)
        .await?;
    Ok(done.rows_affected())
}

/// `DELETE execom/<member_id>/`.
pub async fn remove(State(st): State<CampusState>, user: AuthUser, Path(link_id): Path<String>) -> ApiResult<Response> {
    let college = manager_campus(&st, &user).await?;
    let holder: Option<String> = sqlx::query_scalar("SELECT user_id FROM user_role_link WHERE id = ?")
        .bind(&link_id)
        .fetch_optional(&st.core.pool)
        .await?;
    let holder = holder.ok_or_else(|| ApiError::bad(NO_LINK))?;
    let mut tx = st.core.pool.begin().await?;
    platform::db::lock_users(&mut tx, &[user.id(), holder.as_str()]).await?;
    let link: Link = sqlx::query_as(
        "SELECT l.id, l.user_id, r.title, r.is_execom_role = 1 AS execom FROM user_role_link l \
         JOIN role r ON r.id = l.role_id WHERE l.id = ? FOR UPDATE OF l",
    )
    .bind(&link_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::bad(NO_LINK))?;
    if link.user_id != holder || !members::is_current(&mut tx, &college, &holder).await? {
        return Err(ApiError::bad(NOT_HERE));
    }
    if let Some(text) = refusal(user.id(), &holder, &link.title, link.execom) {
        return Err(ApiError::bad(text));
    }
    delete_links(&mut tx, &[&link.id]).await?;
    if let Some((code, seat)) = seat(&link.title) {
        clear_seat(&mut tx, &college, code, seat, &holder, user.id()).await?;
    }
    let entry = Entry {
        action: Action::CampusRoleRemove,
        actor_id: user.id(),
        subject_id: Some(&holder),
        ig_id: None,
        entity_name: "user_role_link",
        entity_id: &link.id,
        old_data: Some(json!({"role": link.title, "college": college})),
        new_data: None,
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    after(&st, &[&holder]).await;
    Ok(envelope::ok_message(DONE))
}
