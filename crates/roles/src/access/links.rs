//! `POST roles/{id}/people/` and `DELETE roles/{id}/people/{link_id}/`:
//! giving a role to a person and taking it back.
//!
//! - A role given here is a verified, active link stamped with who gave it
//!   and an optional future expiry, made through [`crate::grant::hold_in`]
//!   as the roles page makes one: an earlier link of the same person, role
//!   and group is revived. Discord hears of it as from the roles page.
//! - A role of scope `ig` or `ig_campus` needs an interest group: the one
//!   asked for, or the group its title names (`AI IGLead`); any other role
//!   takes none.
//! - Taking back revokes the link (`revoked_at`, `revoked_by`) instead of
//!   deleting it, so an undo can restore it; Discord hears of the removal
//!   when no other link of the role remains.
//! - Not here: the Admins role (role verification), and Intern, Intern Lead,
//!   Mentor and Company, which need their own details on the roles page.
//!   A system role needs `role.manage` too ([`rules::system_role`]). No one
//!   gives or takes back their own roles, compared by the id of the locked
//!   row, not the id asked for (ACC-3).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::permission::audit::{AuditEntry, record};
use platform::permission::{Permission, ScopeKind};
use serde_json::{Value, json};
use sqlx::MySqlConnection;
use users::verification::write::OWN;

use super::model::{self, NO_GROUP, NO_PERSON, RoleRow, pick, time};
use super::rules::{self, Without};
use super::state::{self, LINK_SELECT, Link, lock_link};
use crate::RolesState;
use crate::bulk::same_user;
use crate::grant::{Flow, Hold, entry, flow, hold_in, lock_active};

/// The body keys of a give.
pub const FIELDS: [&str; 3] = ["user_id", "ig_id", "expires_at"];
/// A role the person already holds there.
pub const ALREADY: &str = "This person already holds this role.";
/// A group for a role that takes none.
pub const NO_IG_NEEDED: &str = "This role takes no interest group.";
/// A group-scoped role without a group.
pub const IG_NEEDED: &str = "This role needs an interest group.";
/// An unknown link of the role.
pub const NO_LINK: &str = "No role link with this id.";
/// A link taken back already.
pub const ALREADY_REVOKED: &str = "This role link is already taken back.";

/// The refusal of a role given through its own flow on the roles page.
///
/// ```
/// assert_eq!(
///     roles::access::links::own_flow("Mentor"),
///     "The Mentor role needs its own details: give it and take it back with /dashboard/roles/user-role/."
/// );
/// ```
pub fn own_flow(title: &str) -> String {
    format!("The {title} role needs its own details: give it and take it back with /dashboard/roles/user-role/.")
}

/// 400 unless the editor may give and take back `row`.
fn editable(row: &RoleRow) -> ApiResult<()> {
    rules::writable(row)?;
    if flow(&row.title) == Flow::Plain { Ok(()) } else { Err(ApiError::bad(own_flow(&row.title))) }
}

/// The interest group of a new link of `row`: `asked`, or the group its
/// title names, checked to exist; none for a role that takes none.
async fn group(conn: &mut MySqlConnection, row: &RoleRow, asked: Option<String>) -> ApiResult<Option<String>> {
    if !matches!(row.scope(), ScopeKind::Ig | ScopeKind::IgCampus) {
        return if asked.is_some() { Err(ApiError::bad(NO_IG_NEEDED)) } else { Ok(None) };
    }
    let found: Option<String> = match (&asked, ScopeKind::ig_code(&row.title)) {
        (Some(id), _) => {
            sqlx::query_scalar("SELECT id FROM interest_group WHERE id = ?").bind(id).fetch_optional(conn).await?
        }
        (None, Some(code)) => {
            let rows: Vec<(String, String)> =
                sqlx::query_as("SELECT id, code FROM interest_group WHERE code = ?").bind(code).fetch_all(conn).await?;
            rows.into_iter().find(|(_, c)| c == code).map(|(id, _)| id)
        }
        (None, None) => return Err(ApiError::bad(IG_NEEDED)),
    };
    found.map(Some).ok_or_else(|| ApiError::bad(if asked.is_some() { NO_GROUP } else { IG_NEEDED }))
}

/// The answer's link: `{link_id, user, ig, assigned_by, created_at, expires_at}`.
async fn link_json(conn: &mut MySqlConnection, link: &Link) -> sqlx::Result<Value> {
    let ids: Vec<&str> = [Some(link.user_id.as_str()), link.assigned_by.as_deref()].into_iter().flatten().collect();
    let people = model::people(&mut *conn, &ids).await?;
    let igs: Vec<&str> = link.ig_id.as_deref().into_iter().collect();
    let groups = model::groups(conn, &igs).await?;
    Ok(json!({
        "link_id": link.id,
        "user": pick(&people, Some(&link.user_id)),
        "ig": pick(&groups, link.ig_id.as_deref()),
        "assigned_by": pick(&people, link.assigned_by.as_deref()),
        "created_at": time(Some(link.created_at)),
        "expires_at": time(link.expires_at),
    }))
}

/// `POST roles/{id}/people/`.
pub async fn give(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e.into_general_error());
    }
    let mut e = Errors::default();
    let id_spec = CharSpec { allow_null: true, allow_blank: true, ..CharSpec::text(36) };
    let user_id = body.char("user_id", &CharSpec::text(36), true).map_err(|m| e.add("user_id", m)).ok().flatten();
    let ig_id =
        body.char("ig_id", &id_spec, false).map_err(|m| e.add("ig_id", m)).ok().flatten().filter(|i| !i.is_empty());
    let now = chrono::Utc::now().naive_utc();
    let expires = rules::expiry(body.get("expires_at"), now).map_err(|m| e.add("expires_at", m)).ok().flatten();
    let Some(user_id) = user_id.filter(|_| e.is_empty()) else { return Err(e.into_general_error()) };
    let mut tx = st.core.pool.begin().await?;
    let uid = lock_active(&mut tx, &user_id).await?.ok_or_else(|| ApiError::NotFoundText(NO_PERSON.to_owned()))?;
    if same_user(&uid, user.id()) {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    let row = model::locked_role(&mut tx, &id, false).await?;
    editable(&row)?;
    rules::system_role(&st.core.permissions, &user, &row).await?;
    let ig = group(&mut tx, &row, ig_id).await?;
    let grants = state::known(&state::grant_set(&mut tx, &row.id).await?);
    let held: Vec<Permission> = grants.iter().map(|(p, _)| *p).collect();
    rules::no_escalation(&st.core.permissions, &user, &held).await?;
    let earlier: Option<Link> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{LINK_SELECT} WHERE user_id = ? AND role_id = ? AND ig_id <=> ? ORDER BY id LIMIT 1"
    )))
    .bind(&uid)
    .bind(&row.id)
    .bind(&ig)
    .fetch_optional(&mut *tx)
    .await?;
    if earlier.as_ref().is_some_and(|l| l.held(now)) {
        return Err(ApiError::bad(ALREADY));
    }
    let hold = Hold { user: &uid, role: &row.id, ig: ig.as_deref(), actor: user.id(), expires };
    let (link_id, _) = hold_in(&mut tx, &hold).await?;
    audit::record(&mut tx, entry(true, user.id(), &uid, (&row.id, &row.title), (&link_id, true))).await?;
    let link = lock_link(&mut tx, &link_id).await?.ok_or_else(|| ApiError::NotFoundText(NO_LINK.to_owned()))?;
    let audit_row = AuditEntry {
        actor: Some(user.id()),
        action: "link.create",
        role_id: Some(&row.id),
        user_id: Some(&uid),
        before: earlier.as_ref().map(Link::json),
        after: Some(link.json()),
        ..AuditEntry::default()
    };
    record(&mut tx, &audit_row).await?;
    let answer = link_json(&mut tx, &link).await?;
    tx.commit().await?;
    mentors::links::Changed::user(&uid).sync(&st.core).await;
    Ok(ok_with(&Message::general("Role given."), &json!({"link": answer})))
}

/// Revokes the locked, unrevoked `link` of `row` with its audit rows, and
/// says whether its holder still holds the role through another link.
///
/// # Errors
/// The last-holder refusal, or a failed query.
pub async fn revoke(
    conn: &mut MySqlConnection,
    actor: &str,
    row: &RoleRow,
    link: &Link,
    undoes: Option<&str>,
) -> ApiResult<bool> {
    let grants = state::known(&state::grant_set(&mut *conn, &row.id).await?);
    let held: Vec<Permission> = grants.iter().map(|(p, _)| *p).collect();
    rules::keep_holders(&mut *conn, &held, Without { link: Some(&link.id), ..Without::default() }).await?;
    sqlx::query("UPDATE user_role_link SET revoked_at = UTC_TIMESTAMP(), revoked_by = ?, is_active = 0 WHERE id = ?")
        .bind(actor)
        .bind(&link.id)
        .execute(&mut *conn)
        .await?;
    audit::record(&mut *conn, entry(false, actor, &link.user_id, (&row.id, &row.title), (&link.id, link.verified)))
        .await?;
    let after = lock_link(&mut *conn, &link.id).await?;
    let audit_row = AuditEntry {
        actor: Some(actor),
        action: "link.revoke",
        role_id: Some(&row.id),
        user_id: Some(&link.user_id),
        before: Some(link.json()),
        after: after.as_ref().map(Link::json),
        undoes,
        ..AuditEntry::default()
    };
    record(&mut *conn, &audit_row).await?;
    let sql = concat!(
        "SELECT EXISTS (SELECT 1 FROM user_role_link l WHERE l.user_id = ? AND l.role_id = ? AND ",
        platform::held_link!("l"),
        ")"
    );
    Ok(sqlx::query_scalar(sql).bind(&link.user_id).bind(&row.id).fetch_one(conn).await?)
}

/// Takes the [`rules::guard`] of the protected permissions role `role_id`
/// grants: callers do so before locking one of its links.
///
/// # Errors
/// A failed query.
pub async fn guard_role(conn: &mut MySqlConnection, role_id: &str) -> sqlx::Result<()> {
    let grants = state::known(&state::grant_set(&mut *conn, role_id).await?);
    let held: Vec<Permission> = grants.iter().map(|(p, _)| *p).collect();
    rules::guard(conn, &held).await
}

/// `DELETE roles/{id}/people/{link_id}/`.
pub async fn take_back(
    State(st): State<RolesState>,
    user: AuthUser,
    Path((id, link_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let mut tx = st.core.pool.begin().await?;
    let owner: Option<(String, String)> = sqlx::query_as("SELECT user_id, role_id FROM user_role_link WHERE id = ?")
        .bind(&link_id)
        .fetch_optional(&mut *tx)
        .await?;
    let (owner, _) = owner.filter(|(_, role)| *role == id).ok_or_else(|| ApiError::NotFoundText(NO_LINK.to_owned()))?;
    if same_user(&owner, user.id()) {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    sqlx::query("SELECT id FROM `user` WHERE id = ? FOR UPDATE").bind(&owner).execute(&mut *tx).await?;
    let row = model::locked_role(&mut tx, &id, false).await?;
    editable(&row)?;
    rules::system_role(&st.core.permissions, &user, &row).await?;
    guard_role(&mut tx, &row.id).await?;
    let link = lock_link(&mut tx, &link_id)
        .await?
        .filter(|l| l.role_id == row.id)
        .ok_or_else(|| ApiError::NotFoundText(NO_LINK.to_owned()))?;
    if link.revoked_at.is_some() {
        return Err(ApiError::bad(ALREADY_REVOKED));
    }
    let still = revoke(&mut tx, user.id(), &row, &link, None).await?;
    tx.commit().await?;
    after_revoke(&st, &row.title, &link.user_id, still).await;
    Ok(ok_with(&Message::general("Role taken back."), &json!({})))
}

/// After a revoke's commit: the holder's cached roles go, and Discord hears
/// of the removal unless another link still holds the role.
pub async fn after_revoke(st: &RolesState, title: &str, user_id: &str, still: bool) {
    st.core.permissions.invalidate(user_id).await;
    if !still {
        st.core.webhooks.bulk_role("delete", title, &[user_id]);
    }
}
