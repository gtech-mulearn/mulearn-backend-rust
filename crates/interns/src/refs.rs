//! How a record shows its team and people (Django `team_ref`, `user_ref`),
//! loaded for a whole page in one query each.

use std::collections::HashMap;
use std::hash::BuildHasher;

use platform::sql::fetch_in;
use serde_json::{Value, json};
use sqlx::MySqlPool;

/// `team_ref(team)`: `{id, name, code, is_active}`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct TeamRef {
    /// `intern_teams.id`.
    pub id: String,
    /// The name.
    pub name: String,
    /// The code.
    pub code: String,
    /// Whether the team is active.
    pub is_active: bool,
}

impl TeamRef {
    /// The wire shape.
    ///
    /// ```
    /// let t = interns::refs::TeamRef { id: "t".into(), name: "Backend".into(), code: "BKN".into(), is_active: true };
    /// assert_eq!(t.json(), serde_json::json!({"id": "t", "name": "Backend", "code": "BKN", "is_active": true}));
    /// ```
    pub fn json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "code": self.code, "is_active": self.is_active})
    }
}

/// `user_ref(user)`: `{id, full_name, muid}`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct UserRef {
    /// `user.id`.
    pub id: String,
    /// The name.
    pub full_name: Option<String>,
    /// The μID.
    pub muid: String,
}

impl UserRef {
    /// The wire shape.
    ///
    /// ```
    /// let u = interns::refs::UserRef { id: "u".into(), full_name: Some("A".into()), muid: "a@mulearn".into() };
    /// assert_eq!(u.json(), serde_json::json!({"id": "u", "full_name": "A", "muid": "a@mulearn"}));
    /// ```
    pub fn json(&self) -> Value {
        json!({"id": self.id, "full_name": self.full_name, "muid": self.muid})
    }
}

/// The teams with these ids.
///
/// # Errors
/// A failed query.
pub async fn teams(pool: &MySqlPool, ids: &[&str]) -> sqlx::Result<HashMap<String, TeamRef>> {
    let ids = unique(ids);
    let rows: Vec<TeamRef> =
        fetch_in(pool, "SELECT id, name, code, is_active FROM intern_teams WHERE id IN ({ids})", &[], &ids).await?;
    Ok(rows.into_iter().map(|t| (t.id.clone(), t)).collect())
}

/// The people with these ids, suspended ones included (Django follows the
/// foreign key without the default manager).
///
/// # Errors
/// A failed query.
pub async fn users(pool: &MySqlPool, ids: &[&str]) -> sqlx::Result<HashMap<String, UserRef>> {
    let ids = unique(ids);
    let rows: Vec<UserRef> =
        fetch_in(pool, "SELECT id, full_name, muid FROM `user` WHERE id IN ({ids})", &[], &ids).await?;
    Ok(rows.into_iter().map(|u| (u.id.clone(), u)).collect())
}

/// The team of `id` from `teams` as JSON, or `null`.
pub fn team_json<S: BuildHasher>(teams: &HashMap<String, TeamRef, S>, id: Option<&str>) -> Value {
    id.and_then(|id| teams.get(id)).map_or(Value::Null, TeamRef::json)
}

/// The person of `id` from `users` as JSON, or `null`.
pub fn user_json<S: BuildHasher>(users: &HashMap<String, UserRef, S>, id: Option<&str>) -> Value {
    id.and_then(|id| users.get(id)).map_or(Value::Null, UserRef::json)
}

/// The ids once each, in first-seen order.
///
/// ```
/// assert_eq!(interns::refs::unique(&["b", "a", "b"]), ["b", "a"]);
/// ```
pub fn unique<'a>(ids: &[&'a str]) -> Vec<&'a str> {
    let mut seen = std::collections::HashSet::with_capacity(ids.len());
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_refs_are_null() {
        let teams = HashMap::new();
        assert_eq!(team_json(&teams, Some("x")), Value::Null);
        assert_eq!(team_json(&teams, None), Value::Null);
        let users = HashMap::from([("u".to_owned(), UserRef { id: "u".into(), full_name: None, muid: "m".into() })]);
        assert_eq!(user_json(&users, Some("u")), json!({"id": "u", "full_name": null, "muid": "m"}));
        assert_eq!(user_json(&users, None), Value::Null);
    }
}
