//! `GET audit/?role=&user=&action=`: the access audit trail, newest first,
//! paged; each entry says whether it can still be undone.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::SortMap;
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::model::{self, RoleRow, pick, time};
use super::read::holders_of;
use crate::RolesState;

/// The actions an undo can reverse.
pub const UNDOABLE: [&str; 7] =
    ["role.create", "role.update", "role.grants", "link.create", "link.revoke", "grant.create", "grant.delete"];

/// One audit entry.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Entry {
    /// `id`.
    pub id: String,
    /// `created_at`.
    pub created_at: NaiveDateTime,
    /// `actor_id`.
    pub actor_id: Option<String>,
    /// `action`.
    pub action: String,
    /// `role_id`.
    pub role_id: Option<String>,
    /// `user_id`.
    pub user_id: Option<String>,
    /// `before_state`, as text.
    pub before_state: Option<String>,
    /// `after_state`, as text.
    pub after_state: Option<String>,
    /// `reason`.
    pub reason: Option<String>,
    /// `undoes`.
    pub undoes: Option<String>,
    /// The entry that undid this one.
    pub undone_by: Option<String>,
}

/// The entry columns, with the entry that undid each.
pub const ENTRY_SELECT: &str = "SELECT a.id, a.created_at, a.actor_id, a.action, a.role_id, a.user_id, \
     CAST(a.before_state AS CHAR) AS before_state, CAST(a.after_state AS CHAR) AS after_state, a.reason, a.undoes, \
     (SELECT u.id FROM access_audit u WHERE u.undoes = a.id ORDER BY u.created_at LIMIT 1) AS undone_by \
     FROM access_audit a";

impl Entry {
    /// Whether an undo may still reverse it: an action [`UNDOABLE`] lists,
    /// not an undo itself, and not undone yet.
    pub fn undoable(&self) -> bool {
        UNDOABLE.contains(&self.action.as_str()) && self.undoes.is_none() && self.undone_by.is_none()
    }

    /// The state before, parsed; `null` when none.
    pub fn before(&self) -> Value {
        parse(self.before_state.as_deref())
    }

    /// The state after, parsed; `null` when none.
    pub fn after(&self) -> Value {
        parse(self.after_state.as_deref())
    }
}

/// A stored JSON state; `null` for none or junk.
///
/// ```
/// assert_eq!(roles::access::audit::parse(Some(r#"{"a":1}"#)), serde_json::json!({"a": 1}));
/// assert_eq!(roles::access::audit::parse(Some("{")), serde_json::Value::Null);
/// assert_eq!(roles::access::audit::parse(None), serde_json::Value::Null);
/// ```
pub fn parse(text: Option<&str>) -> Value {
    text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null)
}

/// The list: newest first.
pub const ENTRIES: List = List {
    count_from: "FROM access_audit a",
    select: ENTRY_SELECT,
    sort: SortMap(&[("created_at", &["a.created_at"]), ("action", &["a.action"])]),
    tiebreak: "a.id",
    default_order: "a.created_at DESC, a.id DESC",
};

/// The filters `role`, `user` and `action` of `raw`, matched exactly.
///
/// ```
/// let w = roles::access::audit::filter(Some("role=r1&action=link.create&x=1"));
/// assert_eq!(w.sql(), "a.role_id = ? AND a.action = ?");
/// assert_eq!(roles::access::audit::filter(Some("user=")).sql(), "TRUE");
/// ```
pub fn filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    for (key, value) in form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        let column = match key.as_ref() {
            "role" => "a.role_id = ?",
            "user" => "a.user_id = ?",
            "action" => "a.action = ?",
            _ => continue,
        };
        let value = value.trim();
        if !value.is_empty() {
            w.and(column, [Arg::Str(value.to_owned())]);
        }
    }
    w
}

/// `entries` as the contract writes them, the people and roles they name
/// read in one query each.
///
/// # Errors
/// A failed query.
pub async fn json(conn: &mut MySqlConnection, entries: &[Entry]) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<&str> = entries.iter().flat_map(|e| [e.actor_id.as_deref(), e.user_id.as_deref()]).flatten().collect();
    let people = model::people(conn, &ids).await?;
    let role_ids: Vec<&str> = entries.iter().filter_map(|e| e.role_id.as_deref()).collect();
    let roles = holders_of(conn, &role_ids).await?;
    Ok(entries
        .iter()
        .map(|e| {
            let role = e
                .role_id
                .as_deref()
                .map_or(Value::Null, |id| roles.get(id).map_or_else(|| removed_role(id, e), RoleRow::reference));
            json!({
                "id": e.id,
                "created_at": time(Some(e.created_at)),
                "actor": pick(&people, e.actor_id.as_deref()),
                "action": e.action,
                "role": role,
                "user": pick(&people, e.user_id.as_deref()),
                "before": e.before(),
                "after": e.after(),
                "reason": e.reason,
                "undoes": e.undoes,
                "undone_by": e.undone_by,
                "undoable": e.undoable(),
            })
        })
        .collect())
}

/// The reference of a role that no longer exists, from the entry's states.
fn removed_role(id: &str, e: &Entry) -> Value {
    let state = [e.before(), e.after()].into_iter().find(|s| s.get("title").is_some()).unwrap_or(Value::Null);
    json!({"id": id, "title": state.get("title"), "key": state.get("key"), "kind": state.get("kind")})
}

/// `GET audit/`.
pub async fn list(State(st): State<RolesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessView).await?;
    let raw = raw.as_deref();
    let w = filter(raw);
    let page = ENTRIES.fetch::<Entry>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let data = json(&mut conn, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// The entry `id`, locked so two undos of it queue.
///
/// # Errors
/// A failed query.
pub async fn lock_entry(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Entry>> {
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM access_audit WHERE id = ? FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(id) = found else { return Ok(None) };
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{ENTRY_SELECT} WHERE a.id = ?"))).bind(id).fetch_optional(conn).await
}
