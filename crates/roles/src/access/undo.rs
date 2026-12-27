//! `POST audit/{id}/undo/`: reverses one audit entry (plan, D4: no second
//! approver, undo instead).
//!
//! An entry is undone only while what it changed is still as it left it;
//! otherwise the later change must be undone first. The undo keeps every
//! rule of the editor (no escalation, a holder for `access.edit`, not
//! one's own access) and is itself an entry naming the one it reverses
//! (`undoes`). What an undo gives back is checked as a give is checked
//! today: the account must still be active, a system role needs
//! `role.manage`, and a direct grant must use a rule it may use and not be
//! held already. Undoable: role creates and edits, grant saves, links given
//! and taken back, direct grants given and taken back. A deleted role is
//! not brought back: its id, holders and history are gone.

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::permission::Permission;
use platform::permission::audit::{AuditEntry, record};
use serde_json::{Value, json};
use sqlx::MySqlConnection;
use users::verification::write::OWN;

use super::audit::{ENTRY_SELECT, Entry, UNDOABLE, json as entries_json, lock_entry};
use super::model::{self, RoleRow};
use super::rules::{self, OWN_ACCESS};
use super::state::{self, Direct, Link, grants_from, lock_link, read_time};
use super::{direct, grants, links, roles};
use crate::RolesState;
use crate::bulk::same_user;
use crate::grant::lock_active;
use crate::write::{refuse_granting_marker, refuse_title, renamed, unique};

/// An unknown entry.
pub const NO_ENTRY: &str = "No audit entry with this id.";
/// An entry undone before.
pub const ALREADY_UNDONE: &str = "This entry was already undone.";
/// What the entry changed has changed again since.
pub const CHANGED_SINCE: &str = "This changed again since. Undo the later change first.";
/// What the entry changed no longer exists.
pub const GONE: &str = "What this entry changed no longer exists.";
/// An undo that would give access back to an account no longer active.
pub const INACTIVE: &str = "This person's account is no longer active.";

/// The refusal of an entry no undo reverses.
///
/// ```
/// assert_eq!(roles::access::undo::not_undoable("seed"), "A seed entry cannot be undone.");
/// ```
pub fn not_undoable(action: &str) -> String {
    format!("A {action} entry cannot be undone.")
}

/// What to do after the commit.
enum Effect {
    Grants,
    User(String),
    Cache(String),
    Link { user: String, title: String, still: bool },
    Renamed { holders: Vec<String>, title: String, old: String },
    Deleted { title: String, grants: bool },
}

/// A direct grant read back from the trail.
fn direct_from(v: &Value) -> Option<Direct> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    Some(Direct {
        id: text("id")?,
        user_id: text("user_id")?,
        permission: text("permission")?,
        scope_rule: text("scope_rule")?,
        ig_id: text("ig_id"),
        reason: text("reason")?,
        expires_at: v.get("expires_at").and_then(read_time),
        created_by: text("created_by"),
        created_at: v.get("created_at").and_then(read_time)?,
    })
}

/// Puts the link back as the trail's `state` recorded it.
async fn restore_link(conn: &mut MySqlConnection, id: &str, state: &Value) -> sqlx::Result<()> {
    let flag = |k: &str| state.get(k).and_then(Value::as_bool).unwrap_or(false);
    let text = |k: &str| state.get(k).and_then(Value::as_str).map(str::to_owned);
    sqlx::query(
        "UPDATE user_role_link SET verified = ?, is_active = ?, revoked_at = ?, revoked_by = ?, expires_at = ?, \
         assigned_by = ? WHERE id = ?",
    )
    .bind(flag("verified"))
    .bind(flag("is_active"))
    .bind(state.get("revoked_at").and_then(read_time))
    .bind(text("revoked_by"))
    .bind(state.get("expires_at").and_then(read_time))
    .bind(text("assigned_by"))
    .bind(id)
    .execute(conn)
    .await
    .map(drop)
}

/// The locked role `id`, or 400 [`GONE`] when it no longer exists.
async fn gone_or(conn: &mut MySqlConnection, id: Option<&str>, exclusive: bool) -> ApiResult<RoleRow> {
    match model::locked_role(conn, id.ok_or_else(|| ApiError::bad(GONE))?, exclusive).await {
        Err(ApiError::NotFoundText(_)) => Err(ApiError::bad(GONE)),
        other => other,
    }
}

/// Undoes a link entry: the person, then the role, then the link are
/// locked, as when it was written.
async fn undo_link(st: &RolesState, conn: &mut MySqlConnection, user: &AuthUser, e: &Entry) -> ApiResult<Effect> {
    let after = e.after();
    let link_id = after.get("link_id").and_then(Value::as_str).ok_or_else(|| ApiError::bad(GONE))?;
    let owner = after.get("user_id").and_then(Value::as_str).unwrap_or_default();
    if same_user(owner, user.id()) {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    let reviving = e.action == "link.revoke";
    if reviving {
        lock_active(&mut *conn, owner).await?.ok_or_else(|| ApiError::bad(INACTIVE))?;
    } else {
        sqlx::query("SELECT id FROM `user` WHERE id = ? FOR UPDATE").bind(owner).execute(&mut *conn).await?;
    }
    let row = gone_or(&mut *conn, after.get("role_id").and_then(Value::as_str), false).await?;
    rules::writable(&row)?;
    rules::system_role(&st.core.permissions, user, &row).await?;
    links::guard_role(&mut *conn, &row.id).await?;
    let link: Link = lock_link(&mut *conn, link_id).await?.ok_or_else(|| ApiError::bad(GONE))?;
    if link.json() != after {
        return Err(ApiError::bad(CHANGED_SINCE));
    }
    let before = e.before();
    if e.action == "link.create" && before.is_null() {
        let still = links::revoke(conn, user.id(), &row, &link, Some(&e.id)).await?;
        return Ok(Effect::Link { user: link.user_id, title: row.title, still });
    }
    if reviving {
        let grants = state::known(&state::grant_set(&mut *conn, &row.id).await?);
        let held: Vec<Permission> = grants.iter().map(|(p, _)| *p).collect();
        rules::no_escalation(&st.core.permissions, user, &held).await?;
    } else {
        let grants = state::known(&state::grant_set(&mut *conn, &row.id).await?);
        let without = rules::Without { link: Some(&link.id), ..rules::Without::default() };
        let held: Vec<Permission> = grants.iter().map(|(p, _)| *p).collect();
        rules::keep_holders(&mut *conn, &held, without).await?;
    }
    restore_link(&mut *conn, &link.id, &before).await?;
    let restored = lock_link(&mut *conn, &link.id).await?;
    let entry = AuditEntry {
        actor: Some(user.id()),
        action: if reviving { "link.create" } else { "link.revoke" },
        role_id: Some(&row.id),
        user_id: Some(&link.user_id),
        before: Some(link.json()),
        after: restored.as_ref().map(Link::json),
        undoes: Some(&e.id),
        ..AuditEntry::default()
    };
    record(&mut *conn, &entry).await?;
    let now = chrono::Utc::now().naive_utc();
    Ok(if reviving && restored.is_some_and(|l| l.held(now)) {
        Effect::User(link.user_id)
    } else {
        let sql = concat!(
            "SELECT EXISTS (SELECT 1 FROM user_role_link l WHERE l.user_id = ? AND l.role_id = ? AND ",
            platform::held_link!("l"),
            ")"
        );
        let still: bool = sqlx::query_scalar(sql).bind(&link.user_id).bind(&row.id).fetch_one(conn).await?;
        Effect::Link { user: link.user_id, title: row.title, still }
    })
}

/// Undoes a direct grant entry.
async fn undo_direct(st: &RolesState, conn: &mut MySqlConnection, user: &AuthUser, e: &Entry) -> ApiResult<Effect> {
    let recorded = if e.action == "grant.create" { e.after() } else { e.before() };
    let d = direct_from(&recorded).ok_or_else(|| ApiError::bad(GONE))?;
    if same_user(&d.user_id, user.id()) {
        return Err(ApiError::Forbidden(OWN_ACCESS.to_owned()));
    }
    if e.action == "grant.create" {
        let found: Option<String> = sqlx::query_scalar("SELECT id FROM `user` WHERE id = ? FOR UPDATE")
            .bind(&d.user_id)
            .fetch_optional(&mut *conn)
            .await?;
        found.ok_or_else(|| ApiError::bad(GONE))?;
    } else {
        lock_active(&mut *conn, &d.user_id).await?.ok_or_else(|| ApiError::bad(INACTIVE))?;
    }
    let current = direct::lock_direct(&mut *conn, &d.user_id, &d.id).await?;
    if e.action == "grant.create" {
        let current = current.ok_or_else(|| ApiError::bad(GONE))?;
        if current.json() != recorded {
            return Err(ApiError::bad(CHANGED_SINCE));
        }
        direct::remove(conn, user.id(), &current, Some(&e.id)).await?;
    } else {
        if current.is_some() {
            return Err(ApiError::bad(CHANGED_SINCE));
        }
        let rule = platform::permission::ScopeRule::parse(&d.scope_rule);
        let p = Permission::named(&d.permission).filter(|p| rule.is_some_and(|r| rules::direct_rules(*p).contains(&r)));
        let p = p.ok_or_else(|| ApiError::bad(GONE))?;
        rules::no_escalation(&st.core.permissions, user, &[p]).await?;
        if let Some(ig) = &d.ig_id {
            let found: Option<String> = sqlx::query_scalar("SELECT id FROM interest_group WHERE id = ?")
                .bind(ig)
                .fetch_optional(&mut *conn)
                .await?;
            found.ok_or_else(|| ApiError::bad(GONE))?;
        }
        if direct::held(&mut *conn, &d.user_id, (&d.permission, &d.scope_rule, d.ig_id.as_deref())).await? {
            return Err(ApiError::bad(direct::ALREADY));
        }
        direct::insert(conn, user.id(), &d, Some(&e.id)).await?;
    }
    Ok(Effect::Cache(d.user_id))
}

/// Undoes a role entry: a grant save, an edit, or a create.
async fn undo_role(st: &RolesState, conn: &mut MySqlConnection, user: &AuthUser, e: &Entry) -> ApiResult<Effect> {
    let row = gone_or(&mut *conn, e.role_id.as_deref(), true).await?;
    match e.action.as_str() {
        "role.grants" => {
            let (Some(before), Some(after)) = (grants_from(&e.before()), grants_from(&e.after())) else {
                return Err(ApiError::bad(GONE));
            };
            if state::grant_set(&mut *conn, &row.id).await? != after {
                return Err(ApiError::bad(CHANGED_SINCE));
            }
            let d = grants::check(st, &mut *conn, user, &row, &before).await?;
            grants::write(conn, user.id(), &row, (&d, &before), (Some("Undo"), Some(&e.id))).await?;
            Ok(Effect::Grants)
        }
        "role.update" => {
            let (before, after) = (e.before(), e.after());
            if state::role(&row) != after {
                return Err(ApiError::bad(CHANGED_SINCE));
            }
            let title = before.get("title").and_then(Value::as_str).unwrap_or(&row.title).to_owned();
            let description = before.get("description").and_then(Value::as_str).map(str::to_owned);
            if title != row.title {
                refuse_title(&mut *conn, &title, &row.id).await?;
            }
            refuse_granting_marker(&mut *conn, &row.id, (&title, row.execom, description.as_deref())).await?;
            sqlx::query("UPDATE role SET title = ?, description = ?, updated_by = ?, updated_at = ? WHERE id = ?")
                .bind(&title)
                .bind(&description)
                .bind(user.id())
                .bind(platform::time::now_micros())
                .bind(&row.id)
                .execute(&mut *conn)
                .await
                .map_err(unique)?;
            let restored = model::role_row(&mut *conn, &row.id).await?.ok_or_else(|| ApiError::bad(GONE))?;
            roles::save_update(&mut *conn, user.id(), &row, &restored, Some(&e.id)).await?;
            let holders: Vec<String> =
                sqlx::query_scalar("SELECT DISTINCT user_id FROM user_role_link WHERE role_id = ?")
                    .bind(&row.id)
                    .fetch_all(conn)
                    .await?;
            Ok(Effect::Renamed { holders, title: restored.title, old: row.title })
        }
        _ => {
            let grants = roles::remove(conn, user.id(), &row, Some(&e.id)).await?;
            Ok(Effect::Deleted { title: row.title, grants })
        }
    }
}

/// `POST audit/{id}/undo/`.
pub async fn undo(State(st): State<RolesState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let mut tx = st.core.pool.begin().await?;
    let e = lock_entry(&mut tx, &id).await?.ok_or_else(|| ApiError::NotFoundText(NO_ENTRY.to_owned()))?;
    if e.undoes.is_some() || !UNDOABLE.contains(&e.action.as_str()) {
        return Err(ApiError::bad(not_undoable(&e.action)));
    }
    if e.undone_by.is_some() {
        return Err(ApiError::bad(ALREADY_UNDONE));
    }
    let effect = match e.action.as_str() {
        "link.create" | "link.revoke" => undo_link(&st, &mut tx, &user, &e).await?,
        "grant.create" | "grant.delete" => undo_direct(&st, &mut tx, &user, &e).await?,
        _ => undo_role(&st, &mut tx, &user, &e).await?,
    };
    let done: Vec<Entry> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{ENTRY_SELECT} WHERE a.undoes = ? LIMIT 1")))
        .bind(&e.id)
        .fetch_all(&mut *tx)
        .await?;
    let answer = entries_json(&mut tx, &done).await?.into_iter().next().unwrap_or(Value::Null);
    tx.commit().await?;
    match effect {
        Effect::Grants => st.core.permissions.grants_changed().await,
        Effect::User(id) => mentors::links::Changed::user(&id).sync(&st.core).await,
        Effect::Cache(id) => st.core.permissions.invalidate(&id).await,
        Effect::Link { user, title, still } => links::after_revoke(&st, &title, &user, still).await,
        Effect::Renamed { holders, title, old } => {
            if title != old {
                renamed(&st.core, &holders, &title, &old).await;
            }
        }
        Effect::Deleted { title, grants } => {
            st.core.webhooks.general_update("role", "delete", &[&title]);
            if grants {
                st.core.permissions.grants_changed().await;
            }
        }
    }
    Ok(ok_with(&Message::general("Undone."), &json!({"entry": answer})))
}
