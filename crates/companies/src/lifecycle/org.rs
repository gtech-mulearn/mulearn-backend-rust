//! The organisation of a verified company (Django
//! `CompanyVerificationSerializer.update`, serializers.py:403-459, and the
//! roles path, dash_roles_serializer.py:407-453).
//!
//! A company keeps the organisation it has (`company.org_id`); one that has
//! none gets a new `Company` organisation with a fresh unique code, and
//! `company.org_id` is set on every path (W4-COM-3). The organisation is
//! found only through `company.org_id` (owner ruling Q5, W4-COM-26). The
//! owner gets a verified membership of it and a verified, active Company
//! role link (W4-COM-20).

use platform::permission::role;
use platform::time::now_micros;
use sqlx::MySqlConnection;

use super::Locked;

/// `organization.org_type` of company organisations.
pub const ORG_TYPE: &str = "Company";

/// Attempts at a free organisation code before giving up.
const CODE_TRIES: usize = 5;

/// The 12-hex-digit organisation code taken from `id` (Django
/// `generate_unique_code`: `uuid4().hex[:12]`).
///
/// ```
/// let id = uuid::Uuid::parse_str("0f3a2b4c-5d6e-4f70-8a9b-0c1d2e3f4a5b").unwrap();
/// assert_eq!(companies::lifecycle::org::code(id), "0f3a2b4c5d6e");
/// ```
pub fn code(id: uuid::Uuid) -> String {
    id.simple().to_string()[..12].to_owned()
}

/// Links `c`'s organisation, its owner's membership and Company role as
/// `actor`; returns the organisation id.
///
/// # Errors
/// A failed write, or no free code after a few tries.
pub async fn link(conn: &mut MySqlConnection, c: &Locked, actor: &str) -> sqlx::Result<String> {
    let org = match existing(conn, c.org_id.as_deref()).await? {
        Some(id) => id,
        None => create(conn, c, actor).await?,
    };
    member(conn, &c.company_user_id, &org, actor).await?;
    company_role(conn, &c.company_user_id).await?;
    Ok(org)
}

/// `org_id` when that organisation still exists.
async fn existing(conn: &mut MySqlConnection, org_id: Option<&str>) -> sqlx::Result<Option<String>> {
    let Some(id) = org_id else { return Ok(None) };
    sqlx::query_scalar("SELECT id FROM organization WHERE id = ?").bind(id).fetch_optional(conn).await
}

/// A new `Company` organisation named after `c`, in its district, set as its
/// `org_id`.
async fn create(conn: &mut MySqlConnection, c: &Locked, actor: &str) -> sqlx::Result<String> {
    let code = free_code(conn).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO organization (id, title, code, org_type, district_id, updated_by, updated_at, created_by,
                                   created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&c.name)
    .bind(&code)
    .bind(ORG_TYPE)
    .bind(&c.district_id)
    .bind(actor)
    .bind(now)
    .bind(actor)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE company SET org_id = ? WHERE id = ?").bind(&id).bind(&c.id).execute(&mut *conn).await?;
    Ok(id)
}

/// An organisation code no organisation has.
async fn free_code(conn: &mut MySqlConnection) -> sqlx::Result<String> {
    for _ in 0..CODE_TRIES {
        let candidate = code(uuid::Uuid::new_v4());
        let taken: Option<i32> = sqlx::query_scalar("SELECT 1 FROM organization WHERE code = ? LIMIT 1")
            .bind(&candidate)
            .fetch_optional(&mut *conn)
            .await?;
        if taken.is_none() {
            return Ok(candidate);
        }
    }
    Err(sqlx::Error::Protocol("no free organisation code".into()))
}

/// The owner's membership of `org`, verified when created (Django
/// `get_or_create`).
async fn member(conn: &mut MySqlConnection, user_id: &str, org: &str, actor: &str) -> sqlx::Result<()> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM user_organization_link WHERE user_id = ? AND org_id = ? LIMIT 1 FOR UPDATE")
            .bind(user_id)
            .bind(org)
            .fetch_optional(&mut *conn)
            .await?;
    if found.is_none() {
        sqlx::query(
            "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
             VALUES (?, ?, ?, 1, ?, ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(user_id)
        .bind(org)
        .bind(actor)
        .bind(now_micros())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The owner's Company role link, verified and active (W4-COM-20); nothing
/// when the role does not exist (as Django).
async fn company_role(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<()> {
    let role_id: Option<String> = sqlx::query_scalar("SELECT id FROM role WHERE title = ? ORDER BY id LIMIT 1")
        .bind(role::COMPANY)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(role_id) = role_id else { return Ok(()) };
    let link: Option<String> = sqlx::query_scalar(
        "SELECT id FROM user_role_link WHERE user_id = ? AND role_id = ? ORDER BY id LIMIT 1 FOR UPDATE",
    )
    .bind(user_id)
    .bind(&role_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = link {
        sqlx::query(
            "UPDATE user_role_link SET verified = 1, is_active = 1, revoked_at = NULL, revoked_by = NULL WHERE id = ?",
        )
        .bind(&id)
        .execute(&mut *conn)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
             VALUES (?, ?, ?, 1, ?, ?, 1, 0)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(user_id)
        .bind(&role_id)
        .bind(user_id)
        .bind(now_micros())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_twelve_lower_hex_digits() {
        for _ in 0..50 {
            let c = code(uuid::Uuid::new_v4());
            assert_eq!(c.len(), 12);
            assert!(c.chars().all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()));
        }
        assert_eq!(ORG_TYPE, "Company");
    }
}
