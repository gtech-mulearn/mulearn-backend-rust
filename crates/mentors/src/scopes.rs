//! What a mentor may act on: the one source of mentor scope (W4-MEN-9).
//!
//! Django read scope from five places that did not agree (grants, MENTOR IG
//! links, approved applications by tier, grants without the application's
//! status, and session authorship; `dash_mentor_helper.get_mentor_scopes`,
//! `get_mentor_overview`, persona_views.py). Here a mentor's scopes are the
//! **active grants of their approved applications** and nothing else: every
//! route that asks "may this mentor act on that interest group, campus or
//! company" reads [`of`] or [`holds`]. A `MENTOR` grant has no scope id.
//!
//! Whether the mentor account is active (`user_mentor.is_active`, Admin
//! deactivation) is a separate question, [`profile_active`].

use std::collections::BTreeSet;

use sqlx::MySqlConnection;

use crate::model::Tier;

/// The SQL of one user's scopes: their active grants on approved
/// applications. Binds the user id. Other crates use it as a subquery.
pub const ACTIVE_GRANTS: &str = "SELECT g.scope_type, g.scope_id FROM mentor_scope_grant g \
     JOIN mentor_application a ON a.id = g.application_id \
     WHERE a.user_id = ? AND a.status = 'APPROVED' AND g.is_active = 1";

/// SQL that is true unless the user in column `$col` has a deactivated
/// mentor profile (Q5, W4-MEN-10): what a deactivated mentor published is
/// not offered. A user without a profile counts as active.
///
/// ```
/// assert_eq!(
///     mentors::author_active!("s.created_by"),
///     "COALESCE((SELECT MAX(cm.is_active) FROM user_mentor cm WHERE cm.user_id = s.created_by), 1) = 1"
/// );
/// ```
#[macro_export]
macro_rules! author_active {
    ($col:literal) => {
        concat!("COALESCE((SELECT MAX(cm.is_active) FROM user_mentor cm WHERE cm.user_id = ", $col, "), 1) = 1")
    };
}

/// One scope a mentor holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, sqlx::FromRow)]
pub struct Scope {
    /// The tier (`scope_type`), as stored.
    pub scope_type: String,
    /// The interest group or organisation id; none for `MENTOR`.
    pub scope_id: Option<String>,
}

impl Scope {
    /// The tier this scope belongs to, if the stored value is one.
    pub fn tier(&self) -> Option<Tier> {
        Tier::parse(&self.scope_type)
    }
}

/// Every scope of `user_id`, each once, ordered by tier then id.
///
/// # Errors
/// A failed query.
pub async fn of(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Vec<Scope>> {
    let sql = format!("SELECT DISTINCT x.scope_type, x.scope_id FROM ({ACTIVE_GRANTS}) x ORDER BY 1, 2");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(conn).await
}

/// The ids of `scopes` of one tier, lower-cased.
///
/// ```
/// use mentors::model::Tier;
/// use mentors::scopes::{Scope, ids};
/// let s = |t: &str, id: Option<&str>| Scope { scope_type: t.into(), scope_id: id.map(Into::into) };
/// let all = [s("IG_MENTOR", Some("IG-1")), s("CAMPUS_MENTOR", Some("c")), s("MENTOR", None)];
/// assert_eq!(ids(&all, Tier::Ig).into_iter().collect::<Vec<_>>(), ["ig-1"]);
/// assert!(ids(&all, Tier::Mentor).is_empty());
/// ```
pub fn ids(scopes: &[Scope], tier: Tier) -> BTreeSet<String> {
    scopes
        .iter()
        .filter(|s| s.tier() == Some(tier))
        .filter_map(|s| s.scope_id.as_deref())
        .map(str::to_lowercase)
        .collect()
}

/// Whether `user_id` holds the scope `(tier, scope_id)`: an active grant on
/// an approved application. `scope_id` is none for `MENTOR`. Ids compare as
/// the columns do (case-insensitively).
///
/// # Errors
/// A failed query.
pub async fn holds(
    conn: &mut MySqlConnection,
    user_id: &str,
    tier: Tier,
    scope_id: Option<&str>,
) -> sqlx::Result<bool> {
    let sql = format!("SELECT EXISTS ({ACTIVE_GRANTS} AND g.scope_type = ? AND g.scope_id <=> ?)");
    let found: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(tier.as_str())
        .bind(scope_id)
        .fetch_one(conn)
        .await?;
    Ok(found)
}

/// Whether `user_id` has a mentor profile that is active
/// (`is_mentor_active`): Admin deactivation turns it off without touching
/// the grants.
///
/// # Errors
/// A failed query.
pub async fn profile_active(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM user_mentor WHERE user_id = ? AND is_active = 1)")
        .bind(user_id)
        .fetch_one(conn)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str, id: Option<&str>) -> Scope {
        Scope { scope_type: t.into(), scope_id: id.map(Into::into) }
    }

    #[test]
    fn ids_keep_one_tier_and_skip_unknown_types() {
        let all = [s("COMPANY_MENTOR", Some("O-1")), s("COMPANY_MENTOR", Some("o-1")), s("OTHER", Some("x"))];
        assert_eq!(ids(&all, Tier::Company).len(), 1);
        assert!(ids(&all, Tier::Campus).is_empty());
        assert_eq!(s("OTHER", None).tier(), None);
        assert_eq!(s("IG_MENTOR", None).tier(), Some(Tier::Ig));
    }
}
