//! `transfer-lead-role/` and `transfer-enabler-role/` (Django's `TransferLeadRoleAPI` and
//! `TransferEnablerRoleAPI`): the Campus Lead hands the Campus Lead or the Lead Enabler office of their college
//! to a current member.
//!
//! Django let a Lead Enabler run both, so a Lead Enabler could replace the Campus Lead; here only a held
//! Campus Lead may (owner default B-Q2, see the confidential list), checked again under the caller's row
//! lock. The checks keep Django's order and texts: the fields, the target account, the caller's college, the
//! target's membership, a transfer to oneself, the role row, then the target's own link ([`hand_over`]).
//! Each transfer is audited (`CAMPUS_LEAD_TRANSFER`) and announced to Discord after commit (W3-CMP-7).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::permission::{Permission, role};
use serde_json::json;
use sqlx::MySqlConnection;

use super::grant::{Handover, Role, hand_over};
use super::{HAS_ROLE, MISSING, NO_ROLE, NO_USER, NOT_IN_COLLEGE, after, field, members};
use crate::CampusState;
use crate::college::{NO_ORG, not_staff};

/// One office a transfer hands over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Office {
    /// The body field with the new holder's μID.
    pub field: &'static str,
    /// The role's title.
    pub title: &'static str,
    /// The success text.
    pub done: &'static str,
}

/// The Campus Lead.
pub const LEAD: Office =
    Office { field: "new_lead_muid", title: role::CAMPUS_LEAD, done: "Assigned new Campus Lead successfully" };

/// The Lead Enabler (Django's text says "Enabler Lead").
pub const ENABLER: Office =
    Office { field: "new_enabler_muid", title: role::LEAD_ENABLER, done: "Assigned new Enabler Lead successfully" };

/// `POST transfer-lead-role/`.
pub async fn lead(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    transfer(&st, &user, &Body::parse(&headers, &bytes)?, LEAD).await
}

/// `POST transfer-enabler-role/`.
pub async fn enabler(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    transfer(&st, &user, &Body::parse(&headers, &bytes)?, ENABLER).await
}

/// The target's id: the active account with the μID of `body[key]`.
///
/// # Errors
/// 400 [`MISSING`] without the field, 400 [`NO_USER`] for an unknown μID, or a failed query.
pub async fn target(st: &CampusState, body: &Body, key: &str) -> ApiResult<String> {
    let muid = field(body, key).ok_or_else(|| ApiError::bad(MISSING))?;
    let mut conn = st.core.pool.acquire().await?;
    members::active_by_muid(&mut conn, &muid).await?.ok_or_else(|| ApiError::bad(NO_USER))
}

/// Locks the caller's and the target's rows, then checks, under the locks, that the target is still active,
/// that the caller has a college, and that the target is a current member of it who is not the caller;
/// returns the college.
///
/// # Errors
/// 400 [`NO_USER`], [`NO_ORG`], [`NOT_IN_COLLEGE`] or [`HAS_ROLE`], or a failed query.
pub async fn locked_college(
    tx: &mut sqlx::Transaction<'_, sqlx::MySql>,
    caller: &str,
    target: &str,
) -> ApiResult<String> {
    platform::db::lock_users(tx, &[caller, target]).await?;
    if !platform::db::is_active(&mut **tx, target).await? {
        return Err(ApiError::bad(NO_USER));
    }
    let college = users::org_verify::campus_college(tx, caller).await?.ok_or_else(|| ApiError::bad(NO_ORG))?;
    if !members::is_current(tx, &college, target).await? {
        return Err(ApiError::bad(NOT_IN_COLLEGE));
    }
    if caller == target {
        return Err(ApiError::bad(HAS_ROLE));
    }
    Ok(college)
}

/// The audit row of a hand-over of `role` at `college` to `target`.
pub struct Transferred<'a> {
    /// The caller.
    pub actor: &'a str,
    /// The new holder.
    pub target: &'a str,
    /// The college.
    pub college: &'a str,
    /// The interest group of a chapter seat.
    pub ig: Option<&'a str>,
    /// The role.
    pub role: &'a Role,
    /// What changed.
    pub handover: &'a Handover,
}

impl Transferred<'_> {
    /// Writes the `CAMPUS_LEAD_TRANSFER` row.
    ///
    /// # Errors
    /// A failed insert.
    pub async fn record(&self, conn: &mut MySqlConnection) -> sqlx::Result<String> {
        audit::record(
            conn,
            Entry {
                action: Action::CampusLeadTransfer,
                actor_id: self.actor,
                subject_id: Some(self.target),
                ig_id: self.ig,
                entity_name: "user_role_link",
                entity_id: &self.handover.link,
                old_data: Some(self.handover.before(self.role)),
                new_data: Some(json!({"role": self.role.title, "holder": self.target, "college": self.college})),
                remarks: None,
            },
        )
        .await
    }
}

/// Hands `office` at the caller's college to the member `body` names.
async fn transfer(st: &CampusState, user: &AuthUser, body: &Body, office: Office) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::CampusManage).await?;
    if !st.core.permissions.roles(user.id()).await?.contains(role::CAMPUS_LEAD) {
        return Err(not_staff());
    }
    let target = target(st, body, office.field).await?;
    let mut tx = st.core.pool.begin().await?;
    let college = locked_college(&mut tx, user.id(), &target).await?;
    let id = members::role_id(&mut tx, office.title).await?.ok_or_else(|| ApiError::bad(NO_ROLE))?;
    // The cached roles may predate a transfer that just took the caller's own Campus Lead link.
    if !members::holds(&mut tx, user.id(), role::CAMPUS_LEAD).await? {
        return Err(not_staff());
    }
    let role = Role { id, title: office.title.to_owned() };
    let handover = hand_over(&mut tx, &college, &role, &target, user.id()).await?;
    let row = Transferred {
        actor: user.id(),
        target: &target,
        college: &college,
        ig: None,
        role: &role,
        handover: &handover,
    };
    row.record(&mut tx).await?;
    tx.commit().await?;
    after(st, &handover.changed(&target)).await;
    Ok(envelope::ok_message(office.done))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offices_keep_djangos_fields_and_texts() {
        assert_eq!((LEAD.field, LEAD.title), ("new_lead_muid", "Campus Lead"));
        assert_eq!((ENABLER.field, ENABLER.title), ("new_enabler_muid", "Lead Enabler"));
        assert_eq!(LEAD.done, "Assigned new Campus Lead successfully");
        assert_eq!(ENABLER.done, "Assigned new Enabler Lead successfully");
    }
}
