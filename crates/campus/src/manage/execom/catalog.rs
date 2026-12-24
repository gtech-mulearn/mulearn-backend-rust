//! `execom/roles/` (Django's `CampusExecomRoleAPI`): the titles the execom may grant, and adding a title to
//! the shared role directory (`campus_execom_role`).
//!
//! The list is what [`super::assign`] accepts: the directory's titles that are no system title (one query
//! that compares through the column's collation; Django ran one query per interest-group-shaped title,
//! W3-CMP-13), and Enabler. Django also listed Lead Enabler and this college's chapter seats, which are now
//! changed through their own routes (B-Q2, B-Q5). A new title is refused when it is, or folds to, any system
//! title (Django's denylist missed the Campus Lead, the Lead Enabler and Enabler) or an interest-group role
//! pattern; it is stored in Python's `str.title()` spelling, and a title already there answers it as stored.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::{Permission, role};
use platform::sql::marks;
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

use super::titles::{collapse, is_ig, python_title};
use crate::CampusState;
use crate::manage::{staff_campus, truthy};

/// Django's 400 without a title.
pub const NO_TITLE: &str = "role_title is required";
/// The directory column's length.
pub const MAX_TITLE: usize = 75;

/// The directory's titles that are no system title: the `RoleType` titles bind first, then the
/// interest-group patterns.
///
/// ```
/// let sql = campus::manage::execom::catalog::plain_sql();
/// assert_eq!(sql.matches('?').count(), 24 + 5);
/// assert!(sql.starts_with("SELECT c.title FROM campus_execom_role c WHERE NOT (c.title IN (?"));
/// ```
pub fn plain_sql() -> String {
    format!(
        "SELECT c.title FROM campus_execom_role c WHERE NOT (c.title IN ({}) OR {})",
        marks(role::FIXED.len()),
        vec!["c.title LIKE ?"; roles::system::SUFFIXES.len()].join(" OR "),
    )
}

/// The assignable titles: `plain` and Enabler, sorted by code point, each once.
///
/// ```
/// let got = campus::manage::execom::catalog::assignable(vec!["Treasurer".into(), "Design Lead".into(), "Treasurer".into()]);
/// assert_eq!(got, ["Design Lead", "Enabler", "Treasurer"]);
/// ```
pub fn assignable(plain: Vec<String>) -> Vec<String> {
    let mut titles: std::collections::BTreeSet<String> = plain.into_iter().collect();
    titles.insert(role::ENABLER.to_owned());
    titles.into_iter().collect()
}

/// `GET execom/roles/`: `{data: [titles]}`.
pub async fn list(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    staff_campus(&st, &user).await?;
    let q = sqlx::query_scalar(sqlx::AssertSqlSafe(plain_sql()));
    let q = role::FIXED.iter().fold(q, |q, title| q.bind(*title));
    let q = roles::system::patterns().into_iter().fold(q, sqlx::query::QueryScalar::bind);
    let plain: Vec<String> = q.fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&json!({ "data": assignable(plain) })))
}

/// Django's 400 for a system title.
///
/// ```
/// assert_eq!(campus::manage::execom::catalog::privileged("Admins"), "Cannot create highly privileged system role: Admins");
/// ```
pub fn privileged(title: &str) -> String {
    format!("Cannot create highly privileged system role: {title}")
}

/// Django's 400 for an interest-group role title.
pub fn ig_role(title: &str) -> String {
    format!(
        "'{title}' is an Interest-Group-specific role — it's managed automatically per campus and can't be added \
         to the shared role directory."
    )
}

/// The 400 for a title longer than the column (Django's insert failed with a 500).
pub fn too_long() -> String {
    format!("Ensure role_title has no more than {MAX_TITLE} characters.")
}

/// The directory entry titled `title` (the collation compares).
async fn entry(conn: &mut MySqlConnection, title: &str) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as("SELECT id, title FROM campus_execom_role WHERE title = ? ORDER BY id LIMIT 1")
        .bind(title)
        .fetch_optional(conn)
        .await
}

/// The entry titled `title`, made by `actor` when missing; whether it was made. A racing write that made
/// it first is read (Django's `get_or_create` retry).
///
/// # Errors
/// A failed query.
pub async fn get_or_create(
    conn: &mut MySqlConnection,
    title: &str,
    actor: &str,
) -> sqlx::Result<(String, String, bool)> {
    if let Some((id, stored)) = entry(conn, title).await? {
        return Ok((id, stored, false));
    }
    let (id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
    let made = sqlx::query(
        "INSERT INTO campus_execom_role (id, title, created_by, created_at, updated_by, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(title)
    .bind(actor)
    .bind(now)
    .bind(actor)
    .bind(now)
    .execute(&mut *conn)
    .await;
    match made {
        Ok(_) => Ok((id, title.to_owned(), true)),
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => {
            let (id, stored) = entry(conn, title).await?.ok_or(sqlx::Error::RowNotFound)?;
            Ok((id, stored, false))
        }
        Err(e) => Err(e),
    }
}

/// `POST execom/roles/`.
pub async fn create(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CampusManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let raw = truthy(&body, "role_title").ok_or_else(|| ApiError::bad(NO_TITLE))?;
    let title = collapse(&raw);
    let mut conn = st.core.pool.acquire().await?;
    if roles::system::is_reserved(&mut conn, &title).await? {
        return Err(ApiError::bad(if is_ig(&title) { ig_role(&title) } else { privileged(&title) }));
    }
    let title = python_title(&title);
    if title.chars().count() > MAX_TITLE {
        return Err(ApiError::bad(too_long()));
    }
    let (id, stored, created) = get_or_create(&mut conn, &title, user.id()).await?;
    let text = if created { "Role created successfully" } else { "Role already exists" };
    Ok(envelope::ok_with(&Message::general(text), &json!({ "id": id, "title": stored })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_texts_are_djangos() {
        assert_eq!(NO_TITLE, "role_title is required");
        assert!(ig_role("AI CampusIGLead").starts_with("'AI CampusIGLead' is an Interest-Group-specific role — "));
        assert!(ig_role("x").ends_with("can't be added to the shared role directory."));
        assert_eq!(too_long(), "Ensure role_title has no more than 75 characters.");
    }
}
