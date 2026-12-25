//! `PATCH dashboard/roles/bulk-assign/{role_id}/`
//! (`UserRoleLinkManagement.patch`): takes the role away from the listed
//! users.
//!
//! - `users` is read as Django's `request_list` reads it: every value of a
//!   repeated form field, or the JSON list (a single value counts as one).
//!   At most [`MAX_USERS`] distinct ids per request (Django had no cap).
//! - `Admins`, `Mentor` and `Company` are refused ([`refusal`]): Admins
//!   change one deliberate grant or removal at a time (discovery D, Q3 and
//!   Q4), and Mentor and Company are removed one user at a time through
//!   `user-role/` (Q7, W3-ROL-22).
//! - The listed users' rows are locked in id order, then their links to the
//!   role (W3-ROL-13). The links of a suspended or erased account stay as
//!   they are, as the holder lists leave those accounts out (ADR 0012). No
//!   one removes the role from themself: 403 [`OWN`] (C1).
//! - Every link of the role the users hold goes, global and interest-group
//!   ones alike; taking Intern or Intern Lead away moves the intern's team
//!   membership as Django does. Each removed link gets an audit row
//!   (W3-ROL-23), written in one insert.
//! - The answer counts users, not links (W3-ROL-13: two links of one user
//!   counted twice). After the commit the users' cached roles are cleared
//!   and Discord hears of the removal, 40 ids a message.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use interns::membership::{self, ActorRole, By, Changed};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::permission::{Permission, role};
use platform::py::to_str;
use platform::sql::{Arg, fetch_in, query_in};
use serde_json::{Value, json};
use users::verification::write::OWN;

use crate::RolesState;
use crate::write::NOT_FOUND;

/// The most user ids one request may list.
pub const MAX_USERS: usize = 1000;

/// `RoleType.MENTOR`.
const MENTOR: &str = "Mentor";

/// The refusal of a list longer than [`MAX_USERS`].
///
/// ```
/// assert_eq!(roles::bulk::too_many(), "At most 1000 users per request.");
/// ```
pub fn too_many() -> String {
    format!("At most {MAX_USERS} users per request.")
}

/// The refusal of a role that is never removed in bulk.
///
/// ```
/// use roles::bulk::refusal;
/// assert_eq!(
///     refusal("Mentor").as_deref(),
///     Some("The 'Mentor' role cannot be removed in bulk. Remove this role per user through user-role/.")
/// );
/// assert!(refusal("Admins").is_some() && refusal("Company").is_some());
/// assert_eq!(refusal("Intern"), None);
/// ```
pub fn refusal(title: &str) -> Option<String> {
    [role::ADMINS, MENTOR, role::COMPANY]
        .contains(&title)
        .then(|| format!("The '{title}' role cannot be removed in bulk. Remove this role per user through user-role/."))
}

/// The body's `users` as `request_list` reads them, each id once, in order;
/// `null` items are dropped, as Django's `pk__in` drops them.
///
/// ```
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// assert_eq!(roles::bulk::requested(&body(json!({"users": ["a", "b", "a", null, 7]}))), ["a", "b", "7"]);
/// assert_eq!(roles::bulk::requested(&body(json!({"users": "a"}))), ["a"]);
/// assert!(roles::bulk::requested(&body(json!({"users": null}))).is_empty());
/// assert!(roles::bulk::requested(&body(json!({}))).is_empty());
/// ```
pub fn requested(body: &Body) -> Vec<String> {
    let values = if body.is_form() {
        body.list("users").and_then(Result::ok).unwrap_or_default()
    } else {
        match body.get("users") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
        }
    };
    let mut seen = BTreeSet::new();
    values.iter().filter(|v| !v.is_null()).map(to_str).filter(|id| seen.insert(id.clone())).collect()
}

/// Django's `_same_user_id`: spaces, case and UUID hyphens do not count.
///
/// ```
/// assert!(roles::bulk::same_user(" AB-cd ", "abcd"));
/// assert!(!roles::bulk::same_user("ab", "abc"));
/// ```
pub fn same_user(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().to_lowercase().replace('-', "");
    norm(a) == norm(b)
}

/// One link to remove.
#[derive(Debug, sqlx::FromRow)]
struct Link {
    id: String,
    user_id: String,
    verified: bool,
    ig_id: Option<String>,
}

/// `PATCH dashboard/roles/bulk-assign/{role_id}/`.
pub async fn remove(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(role_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let mut tx = st.core.pool.begin().await?;
    // Shared: a rename or delete of the role waits for the removal.
    let role: Option<(String, String)> = sqlx::query_as("SELECT id, title FROM role WHERE id = ? FOR SHARE")
        .bind(&role_id)
        .fetch_optional(&mut *tx)
        .await?;
    let (id, title) = role.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if let Some(text) = refusal(&title) {
        return Err(ApiError::bad(text));
    }
    let users = requested(&Body::parse_object(&headers, &bytes)?);
    if users.len() > MAX_USERS {
        return Err(ApiError::bad(too_many()));
    }
    platform::db::lock_users(&mut tx, &users).await?;
    let sql = concat!(
        "SELECT l.id, l.user_id, l.verified, l.ig_id FROM user_role_link l JOIN `user` u ON u.id = l.user_id
         WHERE l.role_id = ? AND ",
        platform::active_user!(),
        " AND l.user_id IN ({ids}) ORDER BY l.id FOR UPDATE"
    );
    let links: Vec<Link> = fetch_in(&mut *tx, sql, &[Arg::Str(id.clone())], &users).await?;
    if links.iter().any(|l| same_user(&l.user_id, user.id())) {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    let link_ids: Vec<&str> = links.iter().map(|l| l.id.as_str()).collect();
    if !link_ids.is_empty() {
        query_in("DELETE FROM user_role_link WHERE id IN ({ids})", &[], &link_ids).execute(&mut *tx).await?;
    }
    let removed: BTreeSet<&str> = links.iter().map(|l| l.user_id.as_str()).collect();
    let mut lost = Changed::default();
    if title == role::INTERN || title == role::INTERN_LEAD {
        let by = By { actor: user.id(), role: ActorRole::Admin, now: platform::time::now_micros() };
        for holder in &removed {
            lost.merge(membership::on_roles_lost(&mut tx, &by, holder, &[title.as_str()]).await?);
        }
    }
    let entries = links.iter().map(|l| Entry {
        action: Action::RoleLinkDelete,
        actor_id: user.id(),
        subject_id: Some(&l.user_id),
        ig_id: l.ig_id.as_deref(),
        entity_name: "user_role_link",
        entity_id: &l.id,
        old_data: Some(json!({"role": title, "verified": l.verified})),
        new_data: None,
        remarks: None,
    });
    audit::record_many(&mut tx, entries.collect()).await?;
    tx.commit().await?;
    let removed: Vec<&str> = removed.into_iter().collect();
    st.core.permissions.invalidate_many(&removed).await;
    st.core.webhooks.bulk_role("delete", &title, &removed);
    lost.sync(&st.core).await;
    Ok(envelope::ok_message(format!("Successfully removed the '{title}' role from {} users", removed.len())))
}
