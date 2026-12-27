//! What the editor reads and answers: roles with their counts, people and
//! interest groups by id (one query per kind, never one per row), and the
//! JSON shapes of the contract.

use std::collections::{BTreeSet, HashMap};
use std::hash::BuildHasher;

use chrono::NaiveDateTime;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::{Access, ScopeKind, role};
use platform::sql::fetch_in;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// An unknown role.
pub const NO_ROLE: &str = "No role with this id.";
/// An unknown person.
pub const NO_PERSON: &str = "No person with this id.";
/// An unknown permission name.
pub const NO_PERMISSION: &str = "No permission with this name.";
/// An unknown interest group.
pub const NO_GROUP: &str = "No interest group with this id.";
/// The fixed titles that only mark an account's state, beside the learner
/// roles of [`platform::capability::is_learner_role`].
pub const MARKERS: [&str; 3] = ["Mulearner", "Pre Member", "Suspended"];

/// The refusal of grants on a role that only marks accounts.
///
/// ```
/// assert_eq!(roles::access::model::marker("Student"), "Student only marks accounts: it takes no grants.");
/// ```
pub fn marker(title: &str) -> String {
    format!("{title} only marks accounts: it takes no grants.")
}

/// One role with its counts: the [`json`](RoleRow::json) of the contract.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct RoleRow {
    /// `role.id`.
    pub id: String,
    /// `role.title`.
    pub title: String,
    /// `role.role_key`; `None` before the seed, or for a role made on the
    /// old roles page since.
    pub role_key: Option<String>,
    /// `role.kind`: `access`, `label` or `system`.
    pub kind: String,
    /// `role.scope_kind`.
    pub scope_kind: String,
    /// `role.is_locked`.
    pub is_locked: bool,
    /// `role.description`.
    pub description: Option<String>,
    /// `role.created_at`.
    pub created_at: NaiveDateTime,
    /// `role.is_execom_role`, for the roles module's audit rows.
    pub execom: bool,
    /// People holding it: distinct users with a held link.
    pub holders: i64,
    /// Its `role_grant` rows.
    pub grants: i64,
}

/// The role columns and counts; append a `WHERE` or `ORDER BY`.
pub const ROLE_SELECT: &str = concat!(
    "SELECT r.id, r.title, r.role_key, CAST(r.kind AS CHAR) AS kind, CAST(r.scope_kind AS CHAR) AS scope_kind, ",
    "r.is_locked, r.description, r.created_at, r.is_execom_role AS execom, ",
    "(SELECT COUNT(DISTINCT l.user_id) FROM user_role_link l WHERE l.role_id = r.id AND ",
    platform::held_link!("l"),
    ") AS holders, (SELECT COUNT(*) FROM role_grant g WHERE g.role_id = r.id) AS grants FROM role r"
);

impl RoleRow {
    /// The Admins role: its grants, title and holders are not edited here
    /// (a lockout would need the break-glass command).
    pub fn read_only(&self) -> bool {
        self.title == role::ADMINS
    }

    /// Where its grants may reach; an unknown stored value reads as none.
    pub fn scope(&self) -> ScopeKind {
        ScopeKind::parse(&self.scope_kind).unwrap_or(ScopeKind::None)
    }

    /// A label: data only, it grants nothing.
    pub fn is_label(&self) -> bool {
        self.kind == "label"
    }

    /// A system role: one the code, its handlers or the Discord bot know by
    /// its title. A row the seed has not reached is judged by its title.
    pub fn is_system(&self) -> bool {
        self.kind == "system" || platform::permission::seed::is_system(&self.title)
    }

    /// A role that only marks accounts, whatever its kind: Student and the
    /// interest groups' member labels (W5-DYN-1: accounts get these without
    /// an admin choosing them, so a grant would reach every learner), and
    /// the [`MARKERS`]. It takes no grants.
    pub fn marks(&self) -> bool {
        let title = platform::search::fold(&self.title);
        platform::capability::is_learner_role(&self.title, self.execom, self.description.as_deref())
            || MARKERS.iter().any(|m| platform::search::fold(m) == title)
    }

    /// The contract's Role.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "key": self.role_key,
            "title": self.title,
            "description": self.description,
            "kind": self.kind,
            "scope_kind": self.scope_kind,
            "locked": self.is_locked,
            "read_only": self.read_only(),
            "marks": self.marks(),
            "holders": self.holders,
            "grants": self.grants,
            "created_at": drf_datetime(self.created_at),
        })
    }

    /// A role reference: `{id, title, key, kind}`.
    pub fn reference(&self) -> Value {
        json!({"id": self.id, "title": self.title, "key": self.role_key, "kind": self.kind})
    }
}

/// The role `id`, unlocked.
///
/// # Errors
/// A failed query.
pub async fn role_row(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<RoleRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{ROLE_SELECT} WHERE r.id = ?"))).bind(id).fetch_optional(conn).await
}

/// The role `id`, its row locked first (`FOR UPDATE` or `FOR SHARE`), or
/// 404 [`NO_ROLE`].
///
/// # Errors
/// An unknown role, or a failed query.
pub async fn locked_role(conn: &mut MySqlConnection, id: &str, exclusive: bool) -> ApiResult<RoleRow> {
    let sql = if exclusive {
        "SELECT id FROM role WHERE id = ? FOR UPDATE"
    } else {
        "SELECT id FROM role WHERE id = ? FOR SHARE"
    };
    let found: Option<String> = sqlx::query_scalar(sql).bind(id).fetch_optional(&mut *conn).await?;
    let id = found.ok_or_else(|| ApiError::NotFoundText(NO_ROLE.to_owned()))?;
    role_row(conn, &id).await?.ok_or_else(|| ApiError::NotFoundText(NO_ROLE.to_owned()))
}

/// `{id, muid, full_name}` of each of `ids` that exists, by id.
///
/// # Errors
/// A failed query.
pub async fn people(conn: &mut MySqlConnection, ids: &[&str]) -> sqlx::Result<HashMap<String, Value>> {
    let ids: Vec<&str> = ids.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
    let rows: Vec<(String, String, String)> =
        fetch_in(conn, "SELECT id, muid, full_name FROM `user` WHERE id IN ({ids})", &[], &ids).await?;
    Ok(rows
        .into_iter()
        .map(|(id, muid, name)| (id.clone(), json!({"id": id, "muid": muid, "full_name": name})))
        .collect())
}

/// `{id, code, name}` of each of `ids` that exists, by id.
///
/// # Errors
/// A failed query.
pub async fn groups(conn: &mut MySqlConnection, ids: &[&str]) -> sqlx::Result<HashMap<String, Value>> {
    let ids: Vec<&str> = ids.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
    let rows: Vec<(String, String, String)> =
        fetch_in(conn, "SELECT id, code, name FROM interest_group WHERE id IN ({ids})", &[], &ids).await?;
    Ok(rows.into_iter().map(|(id, code, name)| (id.clone(), json!({"id": id, "code": code, "name": name}))).collect())
}

/// The entry of `map` for `id`; `null` for none or an unknown id.
///
/// ```
/// use std::collections::HashMap;
/// use serde_json::{json, Value};
/// let map = HashMap::from([("a".to_string(), json!({"id": "a"}))]);
/// assert_eq!(roles::access::model::pick(&map, Some("a")), json!({"id": "a"}));
/// assert_eq!(roles::access::model::pick(&map, Some("b")), Value::Null);
/// assert_eq!(roles::access::model::pick(&map, None), Value::Null);
/// ```
pub fn pick<S: BuildHasher>(map: &HashMap<String, Value, S>, id: Option<&str>) -> Value {
    id.and_then(|id| map.get(id)).cloned().unwrap_or(Value::Null)
}

/// A scope as the contract writes it: `"everywhere"`, `{"igs": [...]}`
/// with each group from `groups` (an id alone when it is unknown), or
/// `null` for nowhere.
///
/// ```
/// use std::collections::{BTreeSet, HashMap};
/// use platform::permission::Access;
/// use serde_json::{json, Value};
/// use roles::access::model::scope;
/// let groups = HashMap::from([("g".to_string(), json!({"id": "g", "code": "ai"}))]);
/// assert_eq!(scope(&Access::Everywhere, &groups), json!("everywhere"));
/// let some = Access::InIgs(BTreeSet::from(["g".to_string(), "h".to_string()]));
/// assert_eq!(scope(&some, &groups), json!({"igs": [{"id": "g", "code": "ai"}, {"id": "h"}]}));
/// assert_eq!(scope(&Access::Nowhere, &groups), Value::Null);
/// ```
pub fn scope<S: BuildHasher>(access: &Access, groups: &HashMap<String, Value, S>) -> Value {
    match access {
        Access::Everywhere => json!("everywhere"),
        Access::InIgs(ids) => {
            let igs: Vec<Value> =
                ids.iter().map(|id| groups.get(id).cloned().unwrap_or_else(|| json!({"id": id}))).collect();
            json!({"igs": igs})
        }
        Access::Nowhere => Value::Null,
    }
}

/// An optional time as the contract writes it.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(1, 2, 3).unwrap();
/// assert_eq!(roles::access::model::time(Some(t)), serde_json::json!("2026-01-05T01:02:03Z"));
/// assert_eq!(roles::access::model::time(None), serde_json::Value::Null);
/// ```
pub fn time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |t| Value::String(drf_datetime(t)))
}

/// The person `id`, or 404 [`NO_PERSON`].
///
/// # Errors
/// An unknown person, or a failed query.
pub async fn person(conn: &mut MySqlConnection, id: &str) -> ApiResult<Value> {
    people(conn, &[id]).await?.remove(id).ok_or_else(|| ApiError::NotFoundText(NO_PERSON.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::RoleRow;

    fn row(title: &str, kind: &str, execom: bool, description: Option<&str>) -> RoleRow {
        RoleRow {
            id: "r".into(),
            title: title.into(),
            role_key: None,
            kind: kind.into(),
            scope_kind: "none".into(),
            is_locked: false,
            description: description.map(str::to_owned),
            created_at: chrono::NaiveDateTime::default(),
            execom,
            holders: 0,
            grants: 0,
        }
    }

    #[test]
    fn a_system_role_is_known_by_its_kind_or_its_title() {
        assert!(row("Judges", "system", false, None).is_system());
        assert!(row("Appraiser", "access", false, None).is_system(), "unseeded, a fixed title");
        assert!(row("WEB IGLead", "access", false, None).is_system());
        assert!(!row("Judges", "access", false, None).is_system());
    }

    #[test]
    fn learner_roles_and_account_states_only_mark_accounts() {
        for title in ["Student", "student", "Mulearner", "Pre Member", "SUSPENDED"] {
            assert!(row(title, "system", false, None).marks(), "{title}");
        }
        assert!(
            row("Web", "access", false, Some("Web Interest Group Member")).marks(),
            "a member label, whatever its kind"
        );
        assert!(!row("Web", "access", true, Some("Web Interest Group Member")).marks(), "an execom role");
        assert!(!row("Fellow", "system", false, None).marks() && !row("Judges", "access", false, None).marks());
    }
}
