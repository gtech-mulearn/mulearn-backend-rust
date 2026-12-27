//! `deactivate/`, `{company_id}/deactivate/` and `{company_id}/reactivate/`
//! (Django `CompanyDeactivateAPI`, `CompanyAdminDeactivateAPI`,
//! `CompanyReactivateAPI`, company_views.py:620-733).
//!
//! The owner deactivates their own verified company; Admins
//! (`company.deactivate`) deactivate any verified one and reactivate a
//! deactivated one. The work is [`lifecycle::deactivate`] and
//! [`lifecycle::reactivate`], each in one transaction with its audit row and
//! notifications (Django sent them after the commit, best effort).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use notify::dispatch::Outbox;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::permission::Permission;

use crate::lifecycle::{self, By};
use crate::{CompaniesState, actor};

/// The owner's refusal (body code 403).
pub const NO_OWN: &str = "Verified company profile not found.";
/// The Admins' refusal (body code 404).
pub const NO_VERIFIED: &str = "Verified company not found.";
/// Reactivation's refusal (body code 404).
pub const NO_DEACTIVATED: &str = "Deactivated company not found.";
/// Deactivation's success.
pub const DEACTIVATED: &str = "Company deactivated successfully.";
/// Reactivation's success.
pub const REACTIVATED: &str = "Company reactivated successfully.";

/// `POST deactivate/`: the owner only (co-admins are excluded, as Django).
pub async fn own(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let wanted = actor::wanted(raw.as_deref());
    let refusal = || ApiError::coded(403, NO_OWN);
    let a =
        actor::resolve(&mut tx, user.id(), wanted.as_deref()).await?.filter(actor::Actor::owns).ok_or_else(refusal)?;
    let c = lifecycle::lock(&mut tx, &a.company.id).await?.filter(|c| c.is("verified")).ok_or_else(refusal)?;
    let mut out = Outbox::new(&st.core);
    lifecycle::deactivate(&mut tx, &mut out, &c, user.id(), By::Owner).await?;
    out.commit(tx).await?;
    Ok(ok_message(DEACTIVATED))
}

/// `POST {company_id}/deactivate/`.
pub async fn by_admin(State(st): State<CompaniesState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CompanyDeactivate).await?;
    let mut tx = st.core.pool.begin().await?;
    let c = lifecycle::lock(&mut tx, &id)
        .await?
        .filter(|c| c.is("verified"))
        .ok_or_else(|| ApiError::coded(404, NO_VERIFIED))?;
    let mut out = Outbox::new(&st.core);
    lifecycle::deactivate(&mut tx, &mut out, &c, user.id(), By::Admin).await?;
    out.commit(tx).await?;
    Ok(ok_message(DEACTIVATED))
}

/// `POST {company_id}/reactivate/`.
pub async fn reactivate(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CompanyDeactivate).await?;
    let mut tx = st.core.pool.begin().await?;
    let c = lifecycle::lock(&mut tx, &id)
        .await?
        .filter(|c| c.is("deactivated"))
        .ok_or_else(|| ApiError::coded(404, NO_DEACTIVATED))?;
    let mut out = Outbox::new(&st.core);
    lifecycle::reactivate(&mut tx, &mut out, &c, user.id()).await?;
    out.commit(tx).await?;
    Ok(ok_message(REACTIVATED))
}
