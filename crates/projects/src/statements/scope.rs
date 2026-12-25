//! `company_scope` / `admin_scope` and `ManageBase.find`: which statements
//! a company or an Admin may manage.
//!
//! A company caller holds `company.workspace` and has registered a verified
//! company that is not deleted; only that company's statements are theirs.
//! An Admin (`problem_statement.admin`) reaches every statement.

use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::Permission;
use platform::sql::Arg;
use sqlx::MySqlConnection;

use super::not_found;
use super::rows::{self, Row};
use crate::ProjectsState;

/// Django's 403 for a company caller without a verified company.
pub const NO_COMPANY: &str = "Verified company profile not found or access denied.";

/// A company, as the notifications and the company scope need it.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Company {
    /// `company.id`.
    pub id: String,
    /// `name`.
    pub name: String,
    /// `company_user_id`: who receives the company's notifications.
    pub company_user_id: String,
}

/// The caller's reach.
#[derive(Debug, Clone)]
pub enum Scope {
    /// A company user: their own verified company's statements.
    Company(Company),
    /// An Admin: every statement.
    Admin,
}

impl Scope {
    /// The caller's scope on the admin (`admin`) or company routes: the
    /// role check (403), then the verified company (403).
    ///
    /// # Errors
    /// Django's 403s, or a database error.
    pub async fn of(st: &ProjectsState, user: &AuthUser, admin: bool) -> ApiResult<Self> {
        if admin {
            st.core.permissions.require(user, Permission::ProblemStatementAdmin).await?;
            return Ok(Self::Admin);
        }
        st.core.permissions.require(user, Permission::CompanyWorkspace).await?;
        let company = sqlx::query_as::<_, Company>(
            "SELECT id, name, company_user_id FROM company
              WHERE company_user_id = ? AND status = 'verified' AND deleted_at IS NULL ORDER BY id LIMIT 1",
        )
        .bind(user.id())
        .fetch_optional(&st.core.pool)
        .await?;
        company.map(Self::Company).ok_or_else(|| ApiError::Forbidden(NO_COMPANY.into()))
    }

    /// The company whose statements these are, `None` for an Admin: the
    /// writers check it again on the locked row.
    pub fn owner(&self) -> Option<&str> {
        match self {
            Self::Company(c) => Some(&c.id),
            Self::Admin => None,
        }
    }

    /// The scope as a filter on `ps`.
    pub fn filter(&self) -> (&'static str, Vec<Arg>) {
        match self {
            Self::Company(c) => ("ps.company_id = ?", vec![Arg::Str(c.id.clone())]),
            Self::Admin => ("TRUE", Vec::new()),
        }
    }

    /// `find`: the statement inside the scope, or 404.
    ///
    /// # Errors
    /// 404 "Problem statement not found.", or a database error.
    pub async fn find(&self, conn: &mut MySqlConnection, id: &str) -> ApiResult<Row> {
        let (filter, args) = self.filter();
        rows::fetch(conn, id, filter, &args).await?.ok_or_else(not_found)
    }
}

/// A verified company that is not deleted (`resolve_company`), locked for
/// share (or for update with `exclusive`) in the caller's transaction.
///
/// # Errors
/// A database error.
pub async fn verified_company(conn: &mut MySqlConnection, id: &str, exclusive: bool) -> sqlx::Result<Option<Company>> {
    let lock = if exclusive { "FOR UPDATE" } else { "FOR SHARE" };
    let sql = format!(
        "SELECT id, name, company_user_id FROM company WHERE id = ? AND status = 'verified' AND deleted_at IS NULL {lock}"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

/// A community (`resolve_community`: an organization of type Community),
/// locked like [`verified_company`].
///
/// # Errors
/// A database error.
pub async fn community(conn: &mut MySqlConnection, id: &str, exclusive: bool) -> sqlx::Result<bool> {
    let lock = if exclusive { "FOR UPDATE" } else { "FOR SHARE" };
    let sql = format!("SELECT id FROM organization WHERE id = ? AND org_type = 'Community' {lock}");
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await?;
    Ok(found.is_some())
}

/// `resolve_muid`: the active user a mention names (blank clears it).
///
/// # Errors
/// 400 "No user found with this muid.", or a database error.
pub async fn mentioned(conn: &mut MySqlConnection, muid: &str) -> ApiResult<Option<String>> {
    let muid = platform::py::strip(muid);
    if muid.is_empty() {
        return Ok(None);
    }
    let sql = format!("SELECT u.id FROM `user` u WHERE u.muid = ? AND {} LIMIT 1", platform::db::ACTIVE);
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(muid).fetch_optional(conn).await?;
    found.map(Some).ok_or_else(|| ApiError::bad("No user found with this muid."))
}
