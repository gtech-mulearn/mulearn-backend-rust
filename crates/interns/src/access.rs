//! The role gates of the intern routes (Django `@role_required`, ADR 0021):
//! the token first, then the permission, then the handler's own checks.

use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::permission::{Access, Permission};

use crate::InternsState;

/// The Intern role (`intern.self`).
///
/// # Errors
/// Django's 403, or a failed role read.
pub async fn intern(st: &InternsState, user: &AuthUser) -> ApiResult<()> {
    st.core.permissions.require(user, Permission::InternSelf).await
}

/// Intern or Admins (`intern.board`).
///
/// # Errors
/// Django's 403, or a failed role read.
pub async fn board(st: &InternsState, user: &AuthUser) -> ApiResult<()> {
    st.core.permissions.require(user, Permission::InternBoard).await
}

/// Intern, Intern Lead or Admins (`intern.minutes_read`).
///
/// # Errors
/// Django's 403, or a failed role read.
pub async fn minutes_read(st: &InternsState, user: &AuthUser) -> ApiResult<()> {
    st.core.permissions.require(user, Permission::InternMinutesRead).await
}

/// Admins or Intern Lead (`intern.manage`).
///
/// # Errors
/// Django's 403, or a failed role read.
pub async fn manage(st: &InternsState, user: &AuthUser) -> ApiResult<()> {
    st.core.permissions.require(user, Permission::InternManage).await
}

/// Whether the caller is an Admin (`intern.admin`), for routes open to
/// others too.
///
/// # Errors
/// A failed role read.
pub async fn is_admin(st: &InternsState, user: &AuthUser) -> ApiResult<bool> {
    Ok(st.core.permissions.access(user, Permission::InternAdmin).await? == Access::Everywhere)
}
