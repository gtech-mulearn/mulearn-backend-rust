//! `POST people/{user_id}/grants/` and `DELETE people/{user_id}/grants/{id}/`:
//! a permission given to one person (plan, D6), with a required reason and
//! an optional expiry, and taking it back.
//!
//! A direct grant uses a rule some role scope allows the permission
//! (`assigned` with an interest group), the caller must hold it everywhere,
//! no one changes their own (compared by the locked row's id), and taking
//! back keeps `access.edit` and `role.manage` held by someone for good. The
//! same grant held already is refused.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::permission::audit::{AuditEntry, record};
use platform::permission::{Permission, ScopeRule};
use serde_json::json;
use sqlx::MySqlConnection;

use super::model::{self, NO_GROUP, NO_PERSON};
use super::person::direct_json;
use super::rules::{self, OWN_ACCESS, Without};
use super::state::{DIRECT_SELECT, Direct};
use crate::RolesState;
use crate::bulk::same_user;
use crate::grant::lock_active;

/// The body keys of a direct grant.
pub const FIELDS: [&str; 5] = ["permission", "scope_rule", "ig_id", "reason", "expires_at"];
/// An unknown direct grant of the person.
pub const NO_GRANT: &str = "No direct grant with this id.";
/// The same grant, unexpired, held already.
pub const ALREADY: &str = "This person already holds this grant.";

/// A checked direct grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// The permission.
    pub permission: Permission,
    /// Its rule.
    pub rule: ScopeRule,
    /// The group of an `assigned` grant.
    pub ig: Option<String>,
    /// Why, 1 to 300 characters.
    pub reason: String,
    /// When it ends.
    pub expires: Option<chrono::NaiveDateTime>,
}

/// Reads a direct grant at `now`: unknown keys, then each field, errors as
/// `general: [{field: [message]}]`.
///
/// ```
/// use platform::form::Body;
/// use platform::permission::{Permission, ScopeRule};
/// use roles::access::direct::read;
/// use serde_json::json;
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(0, 0, 0).unwrap();
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// let w = read(&body(json!({"permission": "event.create", "scope_rule": "assigned", "ig_id": "g", "reason": " cover "})), now).unwrap();
/// assert_eq!((w.permission, w.rule, w.ig.as_deref(), w.reason.as_str()), (Permission::EventCreate, ScopeRule::Assigned, Some("g"), "cover"));
/// let refused = |v| read(&body(v), now).is_err();
/// assert!(refused(json!({"permission": "event.create", "scope_rule": "assigned", "reason": "r"})), "assigned needs a group");
/// assert!(refused(json!({"permission": "voucher.view", "scope_rule": "everywhere", "ig_id": "g", "reason": "r"})), "only assigned takes a group");
/// assert!(refused(json!({"permission": "voucher.view", "scope_rule": "everywhere", "reason": " "})), "a reason is required");
/// assert!(refused(json!({"permission": "voucher.view", "scope_rule": "assigned", "ig_id": "g", "reason": "r"})), "a rule the permission never uses");
/// assert!(refused(json!({"permission": "voucher.nope", "scope_rule": "everywhere", "reason": "r"})));
/// assert!(refused(json!({"permission": "voucher.view", "scope_rule": "everywhere", "reason": "r", "user_id": "x"})));
/// ```
///
/// # Errors
/// The field errors.
pub fn read(body: &Body, now: chrono::NaiveDateTime) -> ApiResult<Wanted> {
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e.into_general_error());
    }
    let mut e = Errors::default();
    let name = body.char("permission", &CharSpec::text(64), true).map_err(|m| e.add("permission", m)).ok().flatten();
    let permission = name.as_deref().and_then(|n| {
        Permission::named(n).or_else(|| {
            e.add("permission", format!("Unknown permission: {n}."));
            None
        })
    });
    let rule = body.char("scope_rule", &CharSpec::text(16), true).map_err(|m| e.add("scope_rule", m)).ok().flatten();
    let rule = rule.as_deref().and_then(|r| {
        ScopeRule::parse(r).or_else(|| {
            e.add("scope_rule", format!("Unknown scope rule: {r}."));
            None
        })
    });
    let id_spec = CharSpec { allow_null: true, allow_blank: true, ..CharSpec::text(36) };
    let ig =
        body.char("ig_id", &id_spec, false).map_err(|m| e.add("ig_id", m)).ok().flatten().filter(|i| !i.is_empty());
    let reason = body.char("reason", &CharSpec::text(300), true).map_err(|m| e.add("reason", m)).ok().flatten();
    let expires = rules::expiry(body.get("expires_at"), now).map_err(|m| e.add("expires_at", m)).ok().flatten();
    if let (Some(p), Some(r)) = (permission, rule) {
        if !rules::direct_rules(p).contains(&r) {
            let names: Vec<&str> = rules::direct_rules(p).iter().map(|r| r.name()).collect();
            e.add(
                "scope_rule",
                format!("{} cannot be granted {}. It may use: {}.", p.name(), r.name(), names.join(", ")),
            );
        }
        match (r == ScopeRule::Assigned, &ig) {
            (true, None) => e.add("ig_id", "An assigned grant needs an interest group."),
            (false, Some(_)) => e.add("ig_id", "Only an assigned grant takes an interest group."),
            _ => {}
        }
    }
    match (permission, rule, reason) {
        (Some(permission), Some(rule), Some(reason)) if e.is_empty() => {
            Ok(Wanted { permission, rule, ig, reason, expires })
        }
        _ => Err(e.into_general_error()),
    }
}

/// Whether `user_id` holds the unexpired direct grant `(permission, rule,
/// ig)` already: a give, and an undo putting one back, refuse a second.
///
/// # Errors
/// A failed query.
pub async fn held(
    conn: &mut MySqlConnection,
    user_id: &str,
    (permission, rule, ig): (&str, &str, Option<&str>),
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_grant WHERE user_id = ? AND permission = ? AND scope_rule = ? AND ig_id <=> ? \
         AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP()))",
    )
    .bind(user_id)
    .bind(permission)
    .bind(rule)
    .bind(ig)
    .fetch_one(conn)
    .await
}

/// Writes the direct grant `d` (a new one, or one an undo puts back with
/// its old id) and its audit row.
///
/// # Errors
/// A failed query.
pub async fn insert(conn: &mut MySqlConnection, actor: &str, d: &Direct, undoes: Option<&str>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO user_grant (id, user_id, permission, scope_rule, ig_id, reason, expires_at, created_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&d.id)
    .bind(&d.user_id)
    .bind(&d.permission)
    .bind(&d.scope_rule)
    .bind(&d.ig_id)
    .bind(&d.reason)
    .bind(d.expires_at)
    .bind(&d.created_by)
    .bind(d.created_at)
    .execute(&mut *conn)
    .await?;
    let entry = AuditEntry {
        actor: Some(actor),
        action: "grant.create",
        user_id: Some(&d.user_id),
        after: Some(d.json()),
        reason: Some(&d.reason),
        undoes,
        ..AuditEntry::default()
    };
    record(conn, &entry).await.map(drop)
}

/// Deletes the direct grant `d`, keeping the protected permissions held,
/// with its audit row.
///
/// # Errors
/// The last-holder refusal, or a failed query.
pub async fn remove(conn: &mut MySqlConnection, actor: &str, d: &Direct, undoes: Option<&str>) -> ApiResult<()> {
    if let Some(p) = Permission::named(&d.permission) {
        rules::keep_holders(&mut *conn, &[p], Without { direct: Some(&d.id), ..Without::default() }).await?;
    }
    sqlx::query("DELETE FROM user_grant WHERE id = ?").bind(&d.id).execute(&mut *conn).await?;
    let entry = AuditEntry {
        actor: Some(actor),
        action: "grant.delete",
        user_id: Some(&d.user_id),
        before: Some(d.json()),
        undoes,
        ..AuditEntry::default()
    };
    record(conn, &entry).await?;
    Ok(())
}

/// The direct grant `id` of `user_id`, locked. The [`rules::guard`] of its
/// permission is taken first, so the lock order matches a link revoke's.
///
/// # Errors
/// A failed query.
pub async fn lock_direct(conn: &mut MySqlConnection, user_id: &str, id: &str) -> sqlx::Result<Option<Direct>> {
    let permission: Option<String> =
        sqlx::query_scalar("SELECT permission FROM user_grant WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(user_id)
            .fetch_optional(&mut *conn)
            .await?;
    if let Some(p) = permission.as_deref().and_then(Permission::named) {
        rules::guard(&mut *conn, &[p]).await?;
    }
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{DIRECT_SELECT} WHERE id = ? AND user_id = ? FOR UPDATE")))
        .bind(id)
        .bind(user_id)
        .fetch_optional(conn)
        .await
}

/// `POST people/{user_id}/grants/`.
pub async fn give(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(user_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let now = chrono::Utc::now().naive_utc();
    let wanted = read(&Body::parse_object(&headers, &bytes)?, now)?;
    rules::no_escalation(&st.core.permissions, &user, &[wanted.permission]).await?;
    let mut tx = st.core.pool.begin().await?;
    let uid = lock_active(&mut tx, &user_id).await?.ok_or_else(|| ApiError::NotFoundText(NO_PERSON.to_owned()))?;
    if same_user(&uid, user.id()) {
        return Err(ApiError::Forbidden(OWN_ACCESS.to_owned()));
    }
    if let Some(ig) = &wanted.ig {
        let found: Option<String> =
            sqlx::query_scalar("SELECT id FROM interest_group WHERE id = ?").bind(ig).fetch_optional(&mut *tx).await?;
        found.ok_or_else(|| ApiError::bad(NO_GROUP))?;
    }
    if held(&mut tx, &uid, (wanted.permission.name(), wanted.rule.name(), wanted.ig.as_deref())).await? {
        return Err(ApiError::bad(ALREADY));
    }
    let d = Direct {
        id: uuid::Uuid::new_v4().to_string(),
        user_id: uid.clone(),
        permission: wanted.permission.name().to_owned(),
        scope_rule: wanted.rule.name().to_owned(),
        ig_id: wanted.ig.clone(),
        reason: wanted.reason.clone(),
        expires_at: wanted.expires,
        created_by: Some(user.id().to_owned()),
        created_at: platform::time::whole_second(now),
    };
    insert(&mut tx, user.id(), &d, None).await?;
    let people = model::people(&mut tx, &[&uid, user.id()]).await?;
    let groups = model::groups(&mut tx, &d.ig_id.as_deref().into_iter().collect::<Vec<_>>()).await?;
    tx.commit().await?;
    st.core.permissions.invalidate(&uid).await;
    Ok(ok_with(&Message::general("Permission given."), &json!({"grant": direct_json(&d, &groups, &people, now)})))
}

/// `DELETE people/{user_id}/grants/{id}/`.
pub async fn take_back(
    State(st): State<RolesState>,
    user: AuthUser,
    Path((user_id, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM `user` WHERE id = ? FOR UPDATE")
        .bind(&user_id)
        .fetch_optional(&mut *tx)
        .await?;
    let uid = found.ok_or_else(|| ApiError::NotFoundText(NO_PERSON.to_owned()))?;
    if same_user(&uid, user.id()) {
        return Err(ApiError::Forbidden(OWN_ACCESS.to_owned()));
    }
    let d = lock_direct(&mut tx, &uid, &id).await?.ok_or_else(|| ApiError::NotFoundText(NO_GRANT.to_owned()))?;
    remove(&mut tx, user.id(), &d, None).await?;
    tx.commit().await?;
    st.core.permissions.invalidate(&uid).await;
    Ok(ok_with(&Message::general("Permission taken back."), &json!({})))
}
