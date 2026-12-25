//! The gates of the mentor routes (Django `@role_required`,
//! `RoleType.ADMIN in JWTUtils.fetch_role`, `mentor_active_required`) and
//! who may decide an application (`_can_verify`, `_is_company_owner_of`,
//! `_is_ig_lead_of`, mentor_views.py:639-725).
//!
//! The order is Django's: the token, then the role, then the lookup
//! (`mentor_active_required` guards only part-2 routes). Only the deciders
//! of an application differ: the check runs before the application is shown
//! to exist (Django answered "not found" to anyone, W4-MEN-31), and an IG
//! lead counts only through verified, active links (W4-MEN-3).

use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::{Access, Permission};
use platform::sql::Arg;
use sqlx::MySqlConnection;

use crate::MentorsState;
use crate::model::Tier;

/// The Mentor role (`mentor.workspace`), or Django's 403.
///
/// # Errors
/// The refusal, or a failed role read.
pub async fn mentor(st: &MentorsState, user: &AuthUser) -> ApiResult<()> {
    st.core.permissions.require(user, Permission::MentorWorkspace).await
}

/// The Mentor role and an active mentor profile (`@role_required([MENTOR])`
/// then `mentor_active_required`): a true 403 with
/// [`companies::actor::MENTOR_INACTIVE`] when the profile is missing or
/// deactivated.
///
/// # Errors
/// Either refusal, or a failed read.
pub async fn active_mentor(st: &MentorsState, user: &AuthUser) -> ApiResult<()> {
    mentor(st, user).await?;
    let mut conn = st.core.pool.acquire().await?;
    if crate::scopes::profile_active(&mut conn, user.id()).await? {
        Ok(())
    } else {
        Err(ApiError::Forbidden(companies::actor::MENTOR_INACTIVE.into()))
    }
}

/// The Admin role (`mentor.admin`), or Django's 403.
///
/// # Errors
/// The refusal, or a failed role read.
pub async fn admin(st: &MentorsState, user: &AuthUser) -> ApiResult<()> {
    st.core.permissions.require(user, Permission::MentorAdmin).await
}

/// Whether the caller is an Admin, for routes open to others too.
///
/// # Errors
/// A failed role read.
pub async fn is_admin(st: &MentorsState, user: &AuthUser) -> ApiResult<bool> {
    Ok(st.core.permissions.access(user, Permission::MentorAdmin).await? == Access::Everywhere)
}

/// The application facts a decision depends on.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Decided {
    /// `mentor_application.id`.
    pub id: String,
    /// The applicant.
    pub user_id: String,
    /// The tier, as stored.
    pub mentor_tier: String,
    /// The organisation.
    pub org_id: Option<String>,
    /// `preferred_ig_ids`, as stored.
    pub preferred_ig_ids: Option<platform::json_text::JsonText>,
    /// The status.
    pub status: String,
}

impl Decided {
    /// The columns [`Decided`] reads, through alias `a`.
    pub const COLUMNS: &'static str =
        "a.id, a.user_id, a.mentor_tier, a.org_id, CAST(a.preferred_ig_ids AS CHAR) AS preferred_ig_ids, a.status";

    /// The application's preferred interest groups, as strings, in order.
    pub fn igs(&self) -> Vec<String> {
        crate::igs::stored(self.preferred_ig_ids.as_ref().map(|j| &j.0))
    }
}

/// The verified company of an organisation, if there is one.
///
/// # Errors
/// A failed query.
pub async fn verified_company(conn: &mut MySqlConnection, org_id: Option<&str>) -> sqlx::Result<Option<String>> {
    let Some(org_id) = org_id else { return Ok(None) };
    sqlx::query_scalar(
        "SELECT id FROM company WHERE org_id = ? AND status = 'verified' ORDER BY created_at, id LIMIT 1",
    )
    .bind(org_id)
    .fetch_optional(conn)
    .await
}

/// Whether `user_id` owns, or is an accepted co-admin of, the verified
/// company of a `COMPANY_MENTOR` application (`_is_company_owner_of`),
/// through [`companies::actor`].
///
/// # Errors
/// A failed query.
pub async fn manages_company(conn: &mut MySqlConnection, user_id: &str, app: &Decided) -> sqlx::Result<bool> {
    if Tier::parse(&app.mentor_tier) != Some(Tier::Company) {
        return Ok(false);
    }
    let Some(company) = verified_company(conn, app.org_id.as_deref()).await? else { return Ok(false) };
    Ok(companies::actor::resolve(conn, user_id, Some(&company)).await?.is_some_and(|a| a.manages()))
}

/// Whether `user_id` leads every preferred interest group of an `IG_MENTOR`
/// application through a verified, active, unrevoked `{code} IGLead` link
/// (`_is_ig_lead_of`; W4-MEN-3). Titles compare in SQL, as Django's
/// case-insensitive match did. An unknown group leaves it to an Admin.
///
/// # Errors
/// A failed query.
pub async fn leads_every_ig(conn: &mut MySqlConnection, user_id: &str, app: &Decided) -> sqlx::Result<bool> {
    let igs = crate::model::distinct_ids(app.igs());
    if Tier::parse(&app.mentor_tier) != Some(Tier::Ig) || igs.is_empty() {
        return Ok(false);
    }
    let sql = concat!(
        "SELECT COUNT(*), CAST(COALESCE(SUM(EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id ",
        "WHERE l.user_id = ? AND r.title = CONCAT(ig.code, ' IGLead') AND ",
        platform::held_link!("l"),
        ")), 0) AS SIGNED) FROM interest_group ig WHERE ig.id IN ({ids})"
    );
    let (found, led): (i64, i64) =
        platform::sql::query_as_in(sql, &[Arg::Str(user_id.to_owned())], &igs).fetch_one(conn).await?;
    Ok(found == igs.len() as i64 && led == found)
}

/// Whether `user_id` may approve or reject `app` (`_can_verify`): never the
/// applicant; for `COMPANY_MENTOR` the company's managers, or an Admin when
/// the organisation has no verified company; for `IG_MENTOR` an Admin or the
/// lead of every group; otherwise Admins.
///
/// # Errors
/// A failed query.
pub async fn can_decide(conn: &mut MySqlConnection, user_id: &str, admin: bool, app: &Decided) -> sqlx::Result<bool> {
    if app.user_id.eq_ignore_ascii_case(user_id) {
        return Ok(false);
    }
    Ok(match Tier::parse(&app.mentor_tier) {
        Some(Tier::Company) => {
            manages_company(conn, user_id, app).await?
                || (admin && verified_company(conn, app.org_id.as_deref()).await?.is_none())
        }
        Some(Tier::Ig) => admin || leads_every_ig(conn, user_id, app).await?,
        _ => admin,
    })
}
