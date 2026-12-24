//! `POST execom/` (Django's `CampusExecomAPI.post`): gives a current member of the caller's college an
//! execom role.
//!
//! Django checked a denylist of sixteen system titles, recognised interest-group titles by a case-sensitive
//! prefix scan, and made Enabler and Lead Enabler always assignable (see the confidential list). Here the
//! title must be in the role directory (`campus_execom_role`) or be Enabler, and nothing a system title
//! folds to is granted: every `RoleType` title and interest-group role pattern is refused
//! ([`roles::system::is_reserved`], case and accents folded, owner default B-Q5), the Campus Lead and the
//! Lead Enabler change through their transfers only (B-Q2), and chapter seats through the chapter routes.
//!
//! The order keeps Django's: the fields, the title's refusal, the account, the caller's college, the
//! membership, the two offices, the directory, the role row's flag, then the grant ([`grant`], which also
//! verifies a pending link again, W3-CMP-17). A directory title without a role row makes one, flagged as an
//! execom role and spelled as the directory spells it. Each grant is audited (`CAMPUS_ROLE_GRANT`) and
//! announced to Discord after commit (W3-CMP-7).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::permission::{Permission, role};
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

use super::titles::{Kind, collapse, is_ig, kind};
use crate::CampusState;
use crate::manage::grant::grant;
use crate::manage::{after, has_college, members, truthy};

/// Django's 400 without a μID or a title.
pub const REQUIRED: &str = "muid and role_title are required";
/// Django's 400 for an unknown, suspended or erased account.
pub const NO_USER: &str = platform::db::NO_USER;
/// Django's 400 for someone who is not a current member of the college.
pub const NOT_MEMBER: &str = "User is not a member of your campus";
/// Django's 400 for the Campus Lead.
pub const LEAD_HERE: &str = "Campus Lead can't be assigned here. Use transfer-lead-role instead.";
/// The 400 for the Lead Enabler (B-Q2).
pub const ENABLER_HERE: &str = "Lead Enabler can't be assigned here. Use transfer-enabler-role instead.";
/// Django's success text.
pub const DONE: &str = "Role assigned successfully";

/// Django's 400 for a system title, as sent.
///
/// ```
/// assert_eq!(campus::manage::execom::assign::privileged("admins"), "Cannot assign highly privileged system role: admins");
/// ```
pub fn privileged(raw: &str) -> String {
    format!("Cannot assign highly privileged system role: {raw}")
}

/// The 400 for an interest-group role title, as sent.
///
/// ```
/// assert_eq!(
///     campus::manage::execom::assign::ig_role("WEB CampusIGLead"),
///     "'WEB CampusIGLead' is an Interest Group role. Use transfer-ig-role or the chapter settings instead."
/// );
/// ```
pub fn ig_role(raw: &str) -> String {
    format!("'{raw}' is an Interest Group role. Use transfer-ig-role or the chapter settings instead.")
}

/// Django's 400 for a title outside the directory, as sent.
pub fn unknown(raw: &str) -> String {
    format!("'{raw}' is not a recognized execom role. Create it in the role directory first.")
}

/// Django's 400 for a role row of another feature.
pub fn in_use(title: &str) -> String {
    format!("'{title}' is already in use by another feature and cannot be assigned as an execom role")
}

/// The refusal of a title before anyone is looked up: a system title other than the Campus Lead, the
/// Lead Enabler (refused later, with their own texts) and Enabler.
///
/// # Errors
/// A failed query.
pub async fn refusal(conn: &mut MySqlConnection, raw: &str) -> sqlx::Result<Option<String>> {
    if kind(raw) != Kind::Other || !roles::system::is_reserved(conn, &collapse(raw)).await? {
        return Ok(None);
    }
    Ok(Some(if is_ig(raw) { ig_role(raw) } else { privileged(raw) }))
}

/// The role a recognised title grants: its id, its title, whether it was made now. Enabler is always
/// recognised; any other title must be in the directory, whose spelling a new role row takes.
///
/// # Errors
/// 400 [`unknown`] or [`in_use`], or a failed query.
pub async fn role_for(conn: &mut MySqlConnection, raw: &str, actor: &str) -> ApiResult<(String, String, bool)> {
    let title = if kind(raw) == Kind::Enabler {
        role::ENABLER.to_owned()
    } else {
        let listed: Option<String> =
            sqlx::query_scalar("SELECT title FROM campus_execom_role WHERE title = ? ORDER BY id LIMIT 1")
                .bind(collapse(raw))
                .fetch_optional(&mut *conn)
                .await?;
        listed.ok_or_else(|| ApiError::bad(unknown(raw)))?
    };
    let found: Option<(String, bool)> =
        sqlx::query_as("SELECT id, is_execom_role = 1 FROM role WHERE title = ? ORDER BY id LIMIT 1")
            .bind(&title)
            .fetch_optional(&mut *conn)
            .await?;
    match found {
        Some((_, false)) => Err(ApiError::bad(in_use(if kind(raw) == Kind::Enabler { &title } else { raw }))),
        Some((id, true)) => Ok((id, title, false)),
        None => {
            let (id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
            sqlx::query(
                "INSERT INTO role (id, title, updated_by, updated_at, created_by, created_at, is_execom_role) \
                 VALUES (?, ?, ?, ?, ?, ?, 1)",
            )
            .bind(&id)
            .bind(&title)
            .bind(actor)
            .bind(now)
            .bind(actor)
            .bind(now)
            .execute(&mut *conn)
            .await?;
            Ok((id, title, true))
        }
    }
}

/// `POST execom/`.
pub async fn assign(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CampusManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let (Some(muid), Some(raw)) = (truthy(&body, "muid"), truthy(&body, "role_title")) else {
        return Err(ApiError::bad(REQUIRED));
    };
    let mut conn = st.core.pool.acquire().await?;
    if let Some(text) = refusal(&mut conn, &raw).await? {
        return Err(ApiError::bad(text));
    }
    let target = members::active_by_muid(&mut conn, &muid).await?.ok_or_else(|| ApiError::bad(NO_USER))?;
    drop(conn);
    let college = has_college(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    platform::db::lock_users(&mut tx, &[user.id(), target.as_str()]).await?;
    if !platform::db::is_active(&mut *tx, &target).await? {
        return Err(ApiError::bad(NO_USER));
    }
    if !members::is_current(&mut tx, &college, &target).await? {
        return Err(ApiError::bad(NOT_MEMBER));
    }
    match kind(&raw) {
        Kind::CampusLead => return Err(ApiError::bad(LEAD_HERE)),
        Kind::LeadEnabler => return Err(ApiError::bad(ENABLER_HERE)),
        Kind::Enabler | Kind::Other => {}
    }
    let (role_id, title, created) = role_for(&mut tx, &raw, user.id()).await?;
    let link = grant(&mut tx, &target, &role_id, user.id()).await?;
    let entry = Entry {
        action: Action::CampusRoleGrant,
        actor_id: user.id(),
        subject_id: Some(&target),
        ig_id: None,
        entity_name: "user_role_link",
        entity_id: &link,
        old_data: None,
        new_data: Some(json!({"role": title, "college": college, "role_created": created})),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    after(&st, &[&target]).await;
    Ok(envelope::ok_message(DONE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusals_quote_the_title_as_sent() {
        assert_eq!(
            unknown(" tres "),
            "' tres ' is not a recognized execom role. Create it in the role directory first."
        );
        assert_eq!(
            in_use("Mentor"),
            "'Mentor' is already in use by another feature and cannot be assigned as an execom role"
        );
        assert_eq!(REQUIRED, "muid and role_title are required");
        assert_eq!(NO_USER, "User not found");
    }
}
