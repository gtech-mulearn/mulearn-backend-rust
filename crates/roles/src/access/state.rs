//! The states the audit trail records before and after each change, and
//! reads back to undo one: a role's own fields, a role's grant set, a role
//! link, a direct grant. Each is read from the database in the write's
//! transaction, so the trail shows what was stored, not what was asked.

use std::collections::BTreeMap;

use chrono::NaiveDateTime;
use platform::permission::{Permission, ScopeRule};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::model::{RoleRow, time};

/// A role's grant set: permission name to scope rule name, in name order.
pub type GrantSet = BTreeMap<String, String>;

/// A role's own fields.
pub fn role(row: &RoleRow) -> Value {
    json!({
        "title": row.title,
        "key": row.role_key,
        "kind": row.kind,
        "scope_kind": row.scope_kind,
        "description": row.description,
        "locked": row.is_locked,
    })
}

/// The stored grants of `role_id`, every row (an unknown name included, so
/// a save that drops it is recorded).
///
/// # Errors
/// A failed query.
pub async fn grant_set(conn: &mut MySqlConnection, role_id: &str) -> sqlx::Result<GrantSet> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT permission, CAST(scope_rule AS CHAR) FROM role_grant WHERE role_id = ?")
            .bind(role_id)
            .fetch_all(conn)
            .await?;
    Ok(rows.into_iter().collect())
}

/// A grant set as the trail and the answers write it: `[{permission,
/// scope_rule}]` in name order.
///
/// ```
/// use roles::access::state::{GrantSet, grants_json};
/// let set = GrantSet::from([("b.x".into(), "everywhere".into()), ("a.y".into(), "assigned".into())]);
/// assert_eq!(grants_json(&set), serde_json::json!([
///     {"permission": "a.y", "scope_rule": "assigned"}, {"permission": "b.x", "scope_rule": "everywhere"}
/// ]));
/// ```
pub fn grants_json(set: &GrantSet) -> Value {
    Value::Array(set.iter().map(|(p, r)| json!({"permission": p, "scope_rule": r})).collect())
}

/// A grant set read back from the trail; `None` when it is not one.
///
/// ```
/// use roles::access::state::{grants_from, grants_json, GrantSet};
/// let set = GrantSet::from([("voucher.view".into(), "everywhere".into())]);
/// assert_eq!(grants_from(&grants_json(&set)), Some(set));
/// assert_eq!(grants_from(&serde_json::json!({"x": 1})), None);
/// assert_eq!(grants_from(&serde_json::json!([{"permission": 1}])), None);
/// ```
pub fn grants_from(value: &Value) -> Option<GrantSet> {
    value
        .as_array()?
        .iter()
        .map(|g| Some((g.get("permission")?.as_str()?.to_owned(), g.get("scope_rule")?.as_str()?.to_owned())))
        .collect()
}

/// The known grants of a set, for a decision: unknown names and rules are
/// left out, as the grant store leaves them out.
///
/// ```
/// use platform::permission::{Permission, ScopeRule};
/// use roles::access::state::{GrantSet, known};
/// let set = GrantSet::from([("voucher.view".into(), "everywhere".into()), ("gone.x".into(), "everywhere".into())]);
/// assert_eq!(known(&set), vec![(Permission::VoucherView, ScopeRule::Everywhere)]);
/// ```
pub fn known(set: &GrantSet) -> Vec<(Permission, ScopeRule)> {
    set.iter().filter_map(|(p, r)| Some((Permission::named(p)?, ScopeRule::parse(r)?))).collect()
}

/// One role link's stored state.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Link {
    /// `id`.
    pub id: String,
    /// `user_id`.
    pub user_id: String,
    /// `role_id`.
    pub role_id: String,
    /// `ig_id`.
    pub ig_id: Option<String>,
    /// `verified`.
    pub verified: bool,
    /// `is_active`.
    pub is_active: bool,
    /// `revoked_at`.
    pub revoked_at: Option<NaiveDateTime>,
    /// `revoked_by`.
    pub revoked_by: Option<String>,
    /// `expires_at`.
    pub expires_at: Option<NaiveDateTime>,
    /// `assigned_by`.
    pub assigned_by: Option<String>,
    /// `created_at`.
    pub created_at: NaiveDateTime,
}

/// The link columns.
pub const LINK_SELECT: &str = "SELECT id, user_id, role_id, ig_id, verified, is_active, revoked_at, revoked_by, \
                               expires_at, assigned_by, created_at FROM user_role_link";

impl Link {
    /// Whether it grants its role now: verified, active, not revoked, not
    /// expired at `now` (`platform::held_link!`).
    pub fn held(&self, now: NaiveDateTime) -> bool {
        self.verified && self.is_active && self.revoked_at.is_none() && self.expires_at.is_none_or(|t| t > now)
    }

    /// The trail's copy: every column an undo restores.
    pub fn json(&self) -> Value {
        json!({
            "link_id": self.id,
            "user_id": self.user_id,
            "role_id": self.role_id,
            "ig_id": self.ig_id,
            "verified": self.verified,
            "is_active": self.is_active,
            "revoked_at": time(self.revoked_at),
            "revoked_by": self.revoked_by,
            "expires_at": time(self.expires_at),
            "assigned_by": self.assigned_by,
        })
    }
}

/// The link `id`, locked.
///
/// # Errors
/// A failed query.
pub async fn lock_link(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Link>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{LINK_SELECT} WHERE id = ? FOR UPDATE")))
        .bind(id)
        .fetch_optional(conn)
        .await
}

/// One direct grant's stored state.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Direct {
    /// `id`.
    pub id: String,
    /// `user_id`.
    pub user_id: String,
    /// `permission`.
    pub permission: String,
    /// `scope_rule`.
    pub scope_rule: String,
    /// `ig_id`.
    pub ig_id: Option<String>,
    /// `reason`.
    pub reason: String,
    /// `expires_at`.
    pub expires_at: Option<NaiveDateTime>,
    /// `created_by`.
    pub created_by: Option<String>,
    /// `created_at`.
    pub created_at: NaiveDateTime,
}

/// The direct grant columns.
pub const DIRECT_SELECT: &str = "SELECT id, user_id, permission, CAST(scope_rule AS CHAR) AS scope_rule, ig_id, \
                                 reason, expires_at, created_by, created_at FROM user_grant";

impl Direct {
    /// Whether it has expired at `now`.
    pub fn expired(&self, now: NaiveDateTime) -> bool {
        self.expires_at.is_some_and(|t| t <= now)
    }

    /// The trail's copy: every column, so an undo of a removal puts the
    /// same row back.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "user_id": self.user_id,
            "permission": self.permission,
            "scope_rule": self.scope_rule,
            "ig_id": self.ig_id,
            "reason": self.reason,
            "expires_at": time(self.expires_at),
            "created_by": self.created_by,
            "created_at": time(Some(self.created_at)),
        })
    }
}

/// Reads a time the trail wrote with [`time`]; `None` for null or junk.
///
/// ```
/// use roles::access::state::read_time;
/// let t = read_time(&serde_json::json!("2026-01-05T01:02:03Z")).unwrap();
/// assert_eq!(roles::access::model::time(Some(t)), serde_json::json!("2026-01-05T01:02:03Z"));
/// assert!(read_time(&serde_json::json!("2026-01-05T01:02:03.250000Z")).is_some());
/// assert_eq!(read_time(&serde_json::Value::Null), None);
/// assert_eq!(read_time(&serde_json::json!("soon")), None);
/// ```
pub fn read_time(value: &Value) -> Option<NaiveDateTime> {
    let text = value.as_str()?.strip_suffix('Z')?;
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok()
}
