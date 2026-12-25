//! The rows outside the mentor tables that a grant or a revoke changes: the
//! Mentor role link, the company organisation link, the mentor profile and
//! the persona, and the after-commit steps they need ([`Changed`]).

use std::collections::BTreeSet;

use platform::Core;
use platform::permission::role;
use platform::time::now_micros;
use sqlx::MySqlConnection;

/// Users whose Mentor role link a transaction changed. After the commit
/// their cached roles go stale and Discord re-reads their roles
/// ([`Changed::sync`]); before it, nothing is sent.
#[must_use = "call Changed::sync after the commit"]
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Changed {
    users: BTreeSet<String>,
}

impl Changed {
    /// One changed user.
    pub fn user(id: &str) -> Self {
        Self { users: BTreeSet::from([id.to_owned()]) }
    }

    /// Adds `other`'s users.
    pub fn merge(&mut self, other: Self) {
        self.users.extend(other.users);
    }

    /// The changed users, in id order.
    ///
    /// ```
    /// let mut c = mentors::links::Changed::user("b");
    /// c.merge(mentors::links::Changed::user("a"));
    /// assert_eq!(c.users().collect::<Vec<_>>(), ["a", "b"]);
    /// ```
    pub fn users(&self) -> impl Iterator<Item = &str> {
        self.users.iter().map(String::as_str)
    }

    /// After the commit: drops the users' cached roles here and in Django,
    /// and queues one Discord role sync per user (`user-role` `update`).
    pub async fn sync(self, core: &Core) {
        if self.users.is_empty() {
            return;
        }
        let ids: Vec<&str> = self.users().collect();
        core.permissions.invalidate_many(&ids).await;
        core.webhooks
            .queue_all(ids.iter().map(|id| platform::webhook::content("user-role", "update", &[id])).collect());
    }
}

/// The Mentor role's id; none when the role does not exist (Django then
/// writes no link).
async fn mentor_role(conn: &mut MySqlConnection) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT id FROM role WHERE title = ? ORDER BY id LIMIT 1")
        .bind(role::MENTOR)
        .fetch_optional(conn)
        .await
}

/// Gives `user_id` a verified, active, unrevoked Mentor link (W4-MEN-5):
/// an existing link is repaired, else one is created by `actor`.
///
/// # Errors
/// A failed query.
pub async fn hold_mentor_role(conn: &mut MySqlConnection, user_id: &str, actor: &str) -> sqlx::Result<()> {
    let Some(role_id) = mentor_role(conn).await? else { return Ok(()) };
    let repaired = sqlx::query(
        "UPDATE user_role_link SET verified = 1, is_active = 1, revoked_at = NULL, revoked_by = NULL \
         WHERE user_id = ? AND role_id = ?",
    )
    .bind(user_id)
    .bind(&role_id)
    .execute(&mut *conn)
    .await?;
    if repaired.rows_affected() > 0 {
        return Ok(());
    }
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM user_role_link WHERE user_id = ? AND role_id = ?)")
            .bind(user_id)
            .bind(&role_id)
            .fetch_one(&mut *conn)
            .await?;
    if exists {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary) \
         VALUES (?, ?, ?, 1, ?, ?, 1, 0)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(&role_id)
    .bind(actor)
    .bind(now_micros())
    .execute(conn)
    .await?;
    Ok(())
}

/// Removes `user_id`'s Mentor links when no approved application of theirs
/// remains, and moves a mentor persona back to learner then (W4-MEN-26).
/// Returns whether the role went.
///
/// # Errors
/// A failed query.
pub async fn drop_mentor_role_if_unused(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<bool> {
    let approved: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM mentor_application WHERE user_id = ? AND status = 'APPROVED')",
    )
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await?;
    if approved {
        return Ok(false);
    }
    if let Some(role_id) = mentor_role(conn).await? {
        sqlx::query("DELETE FROM user_role_link WHERE user_id = ? AND role_id = ?")
            .bind(user_id)
            .bind(&role_id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(true)
}

/// Moves `user_id`'s persona back to learner when it points at a scope they
/// no longer hold, or when they hold none (W4-MEN-26).
///
/// # Errors
/// A failed query.
pub async fn settle_persona(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<()> {
    let sql = format!(
        "UPDATE user_settings s SET s.active_persona = 'learner', s.active_scope_type = NULL, s.active_scope_id = NULL, \
         s.updated_at = ? WHERE s.user_id = ? AND s.active_persona = 'mentor' AND (NOT EXISTS ({g}) \
         OR (s.active_scope_type IS NOT NULL AND NOT EXISTS ({g} AND g.scope_type = s.active_scope_type \
         AND g.scope_id <=> s.active_scope_id)))",
        g = crate::scopes::ACTIVE_GRANTS
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(now_micros())
        .bind(user_id)
        .bind(user_id)
        .bind(user_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Gives `user_id` a verified link to `org_id` (a company mentor's
/// employer): an existing link is verified, else one is created.
///
/// # Errors
/// A failed query.
pub async fn hold_org_link(conn: &mut MySqlConnection, user_id: &str, org_id: &str, actor: &str) -> sqlx::Result<()> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM user_organization_link WHERE user_id = ? AND org_id = ? LIMIT 1")
            .bind(user_id)
            .bind(org_id)
            .fetch_optional(&mut *conn)
            .await?;
    if found.is_some() {
        sqlx::query("UPDATE user_organization_link SET verified = 1 WHERE user_id = ? AND org_id = ?")
            .bind(user_id)
            .bind(org_id)
            .execute(conn)
            .await?;
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, is_alumni, created_by, created_at) \
         VALUES (?, ?, ?, 1, 0, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(org_id)
    .bind(actor)
    .bind(now_micros())
    .execute(conn)
    .await?;
    Ok(())
}

/// The mentor profile fields a write may set; `None` keeps a value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    /// `about`.
    pub about: Option<String>,
    /// `expertise`.
    pub expertise: Option<String>,
    /// `hours`.
    pub hours: Option<String>,
}

/// Creates `user_id`'s mentor profile when they have none, else sets the
/// given fields on it (`UserMentor.objects.get_or_create` and the update of
/// the non-`None` values). The caller holds the user's row lock
/// (W4-MEN-21). Returns the profile id.
///
/// # Errors
/// A failed query.
pub async fn upsert_profile(
    conn: &mut MySqlConnection,
    user_id: &str,
    actor: &str,
    fields: &Profile,
) -> sqlx::Result<String> {
    let now = now_micros();
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM user_mentor WHERE user_id = ? ORDER BY created_at, id LIMIT 1")
            .bind(user_id)
            .fetch_optional(&mut *conn)
            .await?;
    if let Some(id) = found {
        if fields != &Profile::default() {
            sqlx::query(
                "UPDATE user_mentor SET about = COALESCE(?, about), expertise = COALESCE(?, expertise), \
                 hours = COALESCE(?, hours), updated_by = ?, updated_at = ? WHERE id = ?",
            )
            .bind(&fields.about)
            .bind(&fields.expertise)
            .bind(&fields.hours)
            .bind(actor)
            .bind(now)
            .bind(&id)
            .execute(conn)
            .await?;
        }
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_mentor (id, user_id, about, expertise, hours, created_by, updated_by, created_at, updated_at, \
         is_active) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1)",
    )
    .bind(&id)
    .bind(user_id)
    .bind(&fields.about)
    .bind(&fields.expertise)
    .bind(&fields.hours)
    .bind(actor)
    .bind(actor)
    .bind(now)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(id)
}

/// Sets `user_id`'s LinkedIn link, creating their `socials` row (with its
/// creator, W4-MEN-22) when they have none.
///
/// # Errors
/// A failed query.
pub async fn set_linkedin(conn: &mut MySqlConnection, user_id: &str, linkedin: Option<&str>) -> sqlx::Result<()> {
    let now = now_micros();
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM socials WHERE user_id = ? ORDER BY id LIMIT 1")
        .bind(user_id)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(id) = found {
        sqlx::query("UPDATE socials SET linkedin = ?, updated_by = ?, updated_at = ? WHERE id = ?")
            .bind(linkedin)
            .bind(user_id)
            .bind(now)
            .bind(id)
            .execute(conn)
            .await?;
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO socials (id, user_id, linkedin, created_by, updated_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(linkedin)
    .bind(user_id)
    .bind(user_id)
    .bind(now)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_users_are_kept_once() {
        let mut c = Changed::user("x");
        c.merge(Changed::user("x"));
        c.merge(Changed::default());
        assert_eq!(c.users().count(), 1);
        assert_eq!(Changed::default().users().count(), 0);
    }
}
