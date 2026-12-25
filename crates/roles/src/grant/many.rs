//! `POST dashboard/roles/bulk-assign/{role_id}/`
//! (`UserRoleLinkManagement.post`, `_assign_members`,
//! `RoleAssignmentSerializer`): one role for many users.
//!
//! - `Admins`, Mentor and Company are refused ([`super::bulk_refusal`]).
//! - Intern and Intern Lead need an active `team_id` and take at most
//!   [`MAX_MEMBERS`] users; each user goes through
//!   [`interns::membership::import`] in their own transaction, and the
//!   refused ones are listed without failing the rest (Django's flow).
//! - Any other role is all or nothing: `users` must be UUIDs, at most
//!   [`crate::bulk::MAX_USERS`]; the users are locked in id order and every
//!   one must be active and hold no link to the role, else a 400 names the
//!   unknown ids and the holders (W3-ROL-8). The links go in one insert,
//!   each with an audit row (W3-ROL-23).
//! - No one gives themself the role (403 [`OWN`]). After the commit the
//!   users' cached roles are cleared and Discord hears `bulk-role update`.

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use interns::membership::{self, ActorRole, By, Changed, Error, Outcome};
use platform::audit;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, Errors, REQUIRED, list_items};
use platform::permission::Permission;
use platform::sql::{Arg, fetch_in, repeat_row};
use platform::time::now_micros;
use serde_json::{Value, json};
use users::verification::write::OWN;

use super::{Flow, Lock, NO_USER, audit_grant, bulk_refusal, entry, flow, loose_date};
use crate::RolesState;
use crate::bulk::{MAX_USERS, requested, same_user, too_many};
use crate::write::NOT_FOUND;

/// The most users one Intern or Intern Lead request may list (Django's
/// `MAX_BULK_MEMBERS`).
pub const MAX_MEMBERS: usize = 200;

/// `uuid.UUID(hex=...)` or `uuid.UUID(int=...)` of a `UUIDField` item, in
/// the canonical spelling.
///
/// ```
/// use roles::grant::many::uuid_item;
/// use serde_json::json;
/// let id = "0a1b2c3d-0000-4000-8000-00000000000f";
/// assert_eq!(uuid_item(&json!("{0A1B2C3D00004000800000000000000F}")).as_deref(), Ok(id));
/// assert_eq!(uuid_item(&json!(format!("urn:uuid:{id}"))).as_deref(), Ok(id));
/// assert_eq!(uuid_item(&json!(15)).as_deref(), Ok("00000000-0000-0000-0000-00000000000f"));
/// assert_eq!(uuid_item(&json!("abc")), Err("Must be a valid UUID.".to_string()));
/// assert!(uuid_item(&json!(-1)).is_err() && uuid_item(&json!(null)).is_err());
/// ```
///
/// # Errors
/// DRF's message.
pub fn uuid_item(v: &Value) -> Result<String, String> {
    let n = match v {
        Value::String(s) => {
            let hex = s.replace("urn:", "").replace("uuid:", "");
            let hex = hex.trim_matches(|c| c == '{' || c == '}').replace('-', "");
            (hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| u128::from_str_radix(&hex, 16).ok())
                .flatten()
        }
        Value::Number(n) => n.as_u64().map(u128::from),
        Value::Bool(b) => Some(u128::from(*b)),
        _ => None,
    };
    n.map(|n| uuid::Uuid::from_u128(n).hyphenated().to_string()).ok_or_else(|| "Must be a valid UUID.".to_owned())
}

/// The 400 of a batch that names unknown users or holders (W3-ROL-8).
///
/// ```
/// use roles::grant::many::invalid_ids;
/// assert_eq!(
///     invalid_ids(&["a"], &["b", "c"]),
///     "One or more user IDs are invalid. Not found: a. Already hold the role: b, c."
/// );
/// assert_eq!(invalid_ids(&[], &["b"]), "One or more user IDs are invalid. Already hold the role: b.");
/// ```
pub fn invalid_ids(unknown: &[&str], holders: &[&str]) -> String {
    let mut text = String::from("One or more user IDs are invalid.");
    if !unknown.is_empty() {
        let _ = write!(text, " Not found: {}.", unknown.join(", "));
    }
    if !holders.is_empty() {
        let _ = write!(text, " Already hold the role: {}.", holders.join(", "));
    }
    text
}

/// `users` as the serializer reads it: UUIDs, each once, in order.
fn users(body: &Body) -> Result<Vec<String>, Errors> {
    let mut e = Errors::default();
    let items = match body.list("users") {
        None => {
            e.add("users", REQUIRED);
            return Err(e);
        }
        Some(Err(m)) => {
            e.add("users", m);
            return Err(e);
        }
        Some(Ok(items)) => items,
    };
    let ids = list_items(&items, uuid_item).map_err(|v| {
        e.set("users", v);
        std::mem::take(&mut e)
    })?;
    let mut out: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// `POST bulk-assign/{role_id}/`.
pub async fn grant(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(role_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let found: Option<(String, String)> =
        sqlx::query_as("SELECT id, title FROM role WHERE id = ?").bind(&role_id).fetch_optional(&st.core.pool).await?;
    let (_, title) = found.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if let Some(text) = bulk_refusal(&title) {
        return Err(ApiError::bad(text));
    }
    let body = Body::parse_object(&headers, &bytes)?;
    if flow(&title) == Flow::Member {
        return members(&st, &user, (&role_id, &title), &body).await;
    }
    if let Some(e) = body.unknown_fields(&["role", "users", "created_by"]) {
        return Err(e.into_response_error());
    }
    let ids = users(&body).map_err(Errors::into_response_error)?;
    if ids.len() > MAX_USERS {
        return Err(ApiError::bad(too_many()));
    }
    let mut tx = st.core.pool.begin().await?;
    platform::db::lock_users(&mut tx, &ids).await?;
    let (role_id, title) =
        super::role(&mut tx, &role_id, Lock::Share).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let sql = concat!(
        "SELECT u.id, EXISTS (SELECT 1 FROM user_role_link l WHERE l.user_id = u.id AND l.role_id = ?) FROM `user` u \
         WHERE u.id IN ({ids}) AND ",
        platform::active_user!(),
        " ORDER BY u.id"
    );
    let rows: Vec<(String, bool)> = fetch_in(&mut *tx, sql, &[Arg::Str(role_id.clone())], &ids).await?;
    let known: HashMap<String, bool> = rows.iter().map(|(id, holds)| (id.to_lowercase(), *holds)).collect();
    let unknown: Vec<&str> = ids.iter().filter(|i| !known.contains_key(*i)).map(String::as_str).collect();
    let holders: Vec<&str> = ids.iter().filter(|i| known.get(*i) == Some(&true)).map(String::as_str).collect();
    if !unknown.is_empty() || !holders.is_empty() {
        let mut e = Errors::default();
        e.add("non_field_errors", invalid_ids(&unknown, &holders));
        return Err(e.into_response_error());
    }
    if rows.iter().any(|(id, _)| same_user(id, user.id())) {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    let given: Vec<(String, String)> = rows.into_iter().map(|(id, _)| (uuid::Uuid::new_v4().to_string(), id)).collect();
    if !given.is_empty() {
        let sql = format!(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary) VALUES {}",
            repeat_row("(?, ?, ?, 1, ?, ?, 1, 0)", given.len())
        );
        let now = now_micros();
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for (link, uid) in &given {
            q = q.bind(link).bind(uid).bind(&role_id).bind(user.id()).bind(now);
        }
        q.execute(&mut *tx).await?;
        let entries = given.iter().map(|(link, uid)| entry(true, user.id(), uid, (&role_id, &title), (link, true)));
        audit::record_many(&mut tx, entries.collect()).await?;
    }
    tx.commit().await?;
    let given: Vec<&str> = given.iter().map(|(_, uid)| uid.as_str()).collect();
    st.core.permissions.invalidate_many(&given).await;
    st.core.webhooks.bulk_role("update", &title, &given);
    Ok(ok_message(format!("Successfully gave {} users '{title}' role", given.len())))
}

/// A truthy body value as text (`if not team_id`).
fn truthy(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null | Value::Bool(false) => None,
        Value::String(s) if s.is_empty() => None,
        Value::Number(n) if n.as_f64() == Some(0.0) => None,
        Value::Array(a) if a.is_empty() => None,
        Value::Object(o) if o.is_empty() => None,
        other => Some(platform::py::to_str(other)),
    }
}

/// The Intern and Intern Lead flow.
async fn members(st: &RolesState, user: &AuthUser, (role_id, title): (&str, &str), body: &Body) -> ApiResult<Response> {
    let Some(team_id) = truthy(body.get("team_id")) else {
        return Err(ApiError::bad(format!("team_id is required when assigning the '{title}' role.")));
    };
    let team: Option<(String, String, String, bool)> =
        sqlx::query_as("SELECT id, name, code, is_active FROM intern_teams WHERE id = ?")
            .bind(&team_id)
            .fetch_optional(&st.core.pool)
            .await?;
    let Some((team_id, name, code, active)) = team else { return Err(ApiError::bad("No team with this id.")) };
    if !active {
        return Err(ApiError::bad(format!("{name} ({code}) is inactive. Activate it first.")));
    }
    let ids = requested(body);
    if ids.is_empty() {
        return Err(ApiError::bad("users must be a non-empty list of user ids."));
    }
    if ids.len() > MAX_MEMBERS {
        return Err(ApiError::bad(format!("At most {MAX_MEMBERS} users per request.")));
    }
    let sql = concat!("SELECT u.id, u.muid FROM `user` u WHERE u.id IN ({ids}) AND ", platform::active_user!());
    let found: Vec<(String, String)> = fetch_in(&st.core.pool, sql, &[], &ids).await?;
    if found.iter().any(|(id, _)| same_user(id, user.id())) {
        return Err(ApiError::Forbidden(OWN.to_owned()));
    }
    let people: HashMap<String, (String, String)> = found.into_iter().map(|p| (p.0.to_lowercase(), p)).collect();
    let dates = (loose_date(body.get("join_date")), loose_date(body.get("end_date")));
    let by = By { actor: user.id(), role: ActorRole::Admin, now: now_micros() };
    let (mut given, mut promoted, mut failed) = (0usize, 0usize, Vec::new());
    let mut changed = Changed::default();
    for id in &ids {
        let Some((uid, muid)) = people.get(&id.to_lowercase()) else {
            failed.push(json!({"user_id": id, "muid": null, "reason": NO_USER}));
            continue;
        };
        let mut tx = st.core.pool.begin().await?;
        let done =
            membership::import(&mut tx, &by, uid, &team_id, title == platform::permission::role::INTERN_LEAD, dates)
                .await;
        let done = match done {
            Ok(ok) => audit_grant(&mut tx, user.id(), uid, (role_id, title)).await.map(|()| ok).map_err(Error::from),
            Err(e) => Err(e),
        };
        match done {
            Ok((outcome, c)) => {
                tx.commit().await?;
                given += 1;
                promoted += usize::from(outcome == Outcome::Promoted);
                changed.merge(c);
            }
            Err(Error::Refused(reason)) => failed.push(json!({"user_id": uid, "muid": muid, "reason": reason})),
            Err(Error::Db(_)) => failed.push(json!({"user_id": uid, "muid": muid, "reason": "Unexpected error."})),
        }
    }
    changed.sync(&st.core).await;
    let text = format!("Gave {given} of {} users the '{title}' role in {name}", ids.len());
    let answer =
        json!({"success_count": given, "promoted_count": promoted, "failed_count": failed.len(), "failed": failed});
    Ok(ok_with(&Message::general(text), &answer))
}
