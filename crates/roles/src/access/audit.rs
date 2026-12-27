//! `GET audit/?role=&user=&action=`: the access audit trail, newest first,
//! paged; each entry says whether it can still be undone.
//!
//! An entry naming a role that no longer exists names it by the last state
//! the trail keeps of it (its delete entry's `before`, else its latest create
//! or change), as an existing role is named by its current title on every
//! entry; or as "Deleted role" when the trail keeps none (a role deleted
//! by the roles page or an interest group's delete). The reference always has
//! a title and a kind, so one deleted role cannot break a client's page.

use std::collections::BTreeMap;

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
    let gone: Vec<&str> = role_ids.iter().copied().filter(|id| !roles.contains_key(*id)).collect();
    let known = last_known(conn, &gone).await?;
    Ok(entries
        .iter()
        .map(|e| {
            let role = e.role_id.as_deref().map_or(Value::Null, |id| {
                roles.get(id).map_or_else(|| removed_role(id, e, known.get(id)), RoleRow::reference)
            });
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

/// The reference of a role that no longer exists: from the last state the
/// trail keeps of it (`known`), as a role that exists is named by its
/// current title on every entry; else from the entry's own states; else
/// [`DELETED_TITLE`] and [`DELETED_KIND`].
fn removed_role(id: &str, e: &Entry, known: Option<&Value>) -> Value {
    let own = || [e.before(), e.after()].into_iter().find(|s| s.get("title").is_some_and(Value::is_string));
    let state = known.cloned().or_else(own).unwrap_or(Value::Null);
    let text = |field: &str| state.get(field).and_then(Value::as_str).map(str::to_owned);
    json!({
        "id": id,
        "title": text("title").unwrap_or_else(|| DELETED_TITLE.to_owned()),
        "key": text("key"),
        "kind": text("kind").unwrap_or_else(|| DELETED_KIND.to_owned()),
    })
}

/// The title of a deleted role the trail keeps no state of.
pub const DELETED_TITLE: &str = "Deleted role";

/// The kind of a deleted role the trail keeps no state of.
pub const DELETED_KIND: &str = "deleted";

/// The last states of roles: a delete's `before` first, then the newest
/// create or change `after`.
const LAST_KNOWN: &str = "SELECT role_id, CAST(IF(action = 'role.delete', before_state, after_state) AS CHAR) \
     FROM access_audit WHERE role_id IN ({ids}) AND action IN ('role.delete', 'role.update', 'role.create') \
     ORDER BY action = 'role.delete' DESC, created_at DESC, id DESC";

/// The last state the trail keeps of each role in `ids` (roles that no
/// longer exist), in one query.
///
/// # Errors
/// A failed query.
async fn last_known(conn: &mut MySqlConnection, ids: &[&str]) -> sqlx::Result<BTreeMap<String, Value>> {
    let rows: Vec<(String, Option<String>)> = platform::sql::fetch_in(conn, LAST_KNOWN, &[], ids).await?;
    Ok(first_titled(rows))
}

/// For each role, the first of its states (in the order given) that has a
/// title.
///
/// ```
/// let rows = vec![
///     ("r1".to_owned(), Some(r#"{"grants": []}"#.to_owned())),
///     ("r1".to_owned(), Some(r#"{"title": "Desk", "kind": "access"}"#.to_owned())),
///     ("r1".to_owned(), Some(r#"{"title": "Older"}"#.to_owned())),
///     ("r2".to_owned(), None),
///     ("r3".to_owned(), Some(r#"{"title": null}"#.to_owned())),
/// ];
/// let known = roles::access::audit::first_titled(rows);
/// assert_eq!(known["r1"]["title"], "Desk");
/// assert!(!known.contains_key("r2"));
/// assert!(!known.contains_key("r3"), "a title that is not text does not count");
/// ```
pub fn first_titled(rows: Vec<(String, Option<String>)>) -> BTreeMap<String, Value> {
    let mut known = BTreeMap::new();
    for (id, state) in rows {
        let state = parse(state.as_deref());
        if state.get("title").is_some_and(Value::is_string) {
            known.entry(id).or_insert(state);
        }
    }
    known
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

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(before: Option<&str>, after: Option<&str>) -> Entry {
        Entry {
            id: "e1".to_owned(),
            created_at: NaiveDateTime::default(),
            actor_id: None,
            action: "link.create".to_owned(),
            role_id: Some("r1".to_owned()),
            user_id: None,
            before_state: before.map(str::to_owned),
            after_state: after.map(str::to_owned),
            reason: None,
            undoes: None,
            undone_by: None,
        }
    }

    #[test]
    fn a_removed_role_is_named_by_the_trail_then_its_own_state_then_deleted() {
        let own = entry(Some(r#"{"title": "Own", "key": "own", "kind": "access"}"#), None);
        let known = json!({"title": "Trail", "key": "trail", "kind": "system"});
        let trail = json!({"id": "r1", "title": "Trail", "key": "trail", "kind": "system"});
        assert_eq!(removed_role("r1", &own, Some(&known)), trail, "the last state wins over an older one");
        assert_eq!(removed_role("r1", &own, None), json!({"id": "r1", "title": "Own", "key": "own", "kind": "access"}));
        let link = entry(None, Some(r#"{"user_id": "u1"}"#));
        assert_eq!(removed_role("r1", &link, Some(&known)), trail);
        assert_eq!(
            removed_role("r1", &link, None),
            json!({"id": "r1", "title": DELETED_TITLE, "key": null, "kind": DELETED_KIND})
        );
        let odd = entry(Some(r#"{"title": null, "key": 3}"#), None);
        assert_eq!(
            removed_role("r1", &odd, None),
            json!({"id": "r1", "title": "Deleted role", "key": null, "kind": "deleted"}),
            "a state whose title is not text does not count"
        );
    }

    #[test]
    fn last_states_prefer_the_delete_then_the_newest() {
        assert!(LAST_KNOWN.contains("IF(action = 'role.delete', before_state, after_state)"));
        assert!(LAST_KNOWN.contains("ORDER BY action = 'role.delete' DESC, created_at DESC, id DESC"));
    }
}
