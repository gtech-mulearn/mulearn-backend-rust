//! The rules every editor write keeps (contract, "Rules every write keeps"):
//! the Admins role is read-only, labels grant nothing, a grant fits its
//! role, no one gives what they do not hold everywhere, no write leaves
//! `access.edit` or `role.manage` without a permanent holder, a system
//! role is given only by holders of `role.manage`, and no one changes their
//! own access. Expiry times are read here too.

use chrono::{DateTime, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::{Access, Permission, Permissions, ScopeKind, ScopeRule};
use serde_json::Value;
use sqlx::MySqlConnection;

use super::model::RoleRow;

/// The permissions that must always keep a holder.
pub const PROTECTED: [Permission; 2] = [Permission::AccessEdit, Permission::RoleManage];

/// The refusal of a change to the Admins role.
pub const ADMINS_READ_ONLY: &str = "The Admins role is not changed here: its grants stay as they are and its holders change through role verification.";
/// The refusal of grants on a label.
pub const LABEL: &str = "A label role grants nothing.";
/// The refusal of a change to one's own direct grants, or of a save that
/// would take away one's own `access.edit`.
pub const OWN_ACCESS: &str = "You can't change your own access. Ask another admin.";
/// An expiry that is not a date and time.
pub const BAD_TIME: &str = "Enter a date and time such as 2027-01-31T18:30:00Z.";
/// An expiry in the past.
pub const PAST: &str = "The expiry must be in the future.";
/// The refusal of giving or taking back a system role without
/// `role.manage`: its title carries powers its grants do not show (the
/// code's title rules, handlers that read titles, the Discord bot).
pub const SYSTEM_ROLE: &str =
    "Giving or taking back a system role needs role.manage: its title carries powers its grants do not show.";

/// 400 [`ADMINS_READ_ONLY`] for the Admins role.
///
/// # Errors
/// The refusal.
pub fn writable(row: &RoleRow) -> ApiResult<()> {
    if row.read_only() { Err(ApiError::bad(ADMINS_READ_ONLY)) } else { Ok(()) }
}

/// The refusal of `grants` on a role of `kind` and `scope`: a label takes
/// none, a sensitive permission goes only on a role of scope none (so it is
/// never held "in one group" yet decided everywhere), and each rule must be
/// one [`ScopeRule::allowed`] gives.
///
/// ```
/// use platform::permission::{Permission, ScopeKind, ScopeRule};
/// use roles::access::rules::fit;
/// assert_eq!(fit(false, ScopeKind::None, &[(Permission::VoucherView, ScopeRule::Everywhere)]), None);
/// assert_eq!(fit(true, ScopeKind::None, &[(Permission::VoucherView, ScopeRule::Everywhere)]).as_deref(), Some("A label role grants nothing."));
/// assert_eq!(fit(true, ScopeKind::None, &[]), None);
/// assert_eq!(
///     fit(false, ScopeKind::None, &[(Permission::CampusRead, ScopeRule::Everywhere)]).as_deref(),
///     Some("campus.read cannot be granted everywhere on a role of scope none. It may use: none.")
/// );
/// assert_eq!(
///     fit(false, ScopeKind::Ig, &[(Permission::EventCreate, ScopeRule::OwnCampus)]).as_deref(),
///     Some("event.create cannot be granted own_campus on a role of scope ig. It may use: everywhere, assigned.")
/// );
/// assert_eq!(
///     fit(false, ScopeKind::Ig, &[(Permission::AccessEdit, ScopeRule::Everywhere)]).as_deref(),
///     Some("access.edit is sensitive: only a role of scope none may grant it.")
/// );
/// assert_eq!(fit(false, ScopeKind::None, &[(Permission::AccessEdit, ScopeRule::Everywhere)]), None);
/// ```
pub fn fit(label: bool, scope: ScopeKind, grants: &[(Permission, ScopeRule)]) -> Option<String> {
    if label && !grants.is_empty() {
        return Some(LABEL.to_owned());
    }
    grants.iter().find_map(|(permission, rule)| {
        if permission.rule().sensitive && scope != ScopeKind::None {
            return Some(format!("{} is sensitive: only a role of scope none may grant it.", permission.name()));
        }
        let allowed = role_rules(*permission, scope);
        (!allowed.contains(rule)).then(|| {
            let names: Vec<&str> = allowed.iter().map(|r| r.name()).collect();
            let names = if names.is_empty() { "none".to_owned() } else { names.join(", ") };
            format!(
                "{} cannot be granted {} on a role of scope {}. It may use: {names}.",
                permission.name(),
                rule.name(),
                scope.name()
            )
        })
    })
}

/// The rules `permission` may use on a role of `scope`: those
/// [`ScopeRule::allowed`] gives, and none for a sensitive permission on a
/// role with a scope. [`fit`] refuses what this leaves out, and the role
/// page offers only these.
///
/// ```
/// use platform::permission::{Permission, ScopeKind, ScopeRule};
/// use roles::access::rules::role_rules;
/// assert_eq!(role_rules(Permission::AccessEdit, ScopeKind::None), [ScopeRule::Everywhere]);
/// assert!(role_rules(Permission::AccessEdit, ScopeKind::Ig).is_empty());
/// assert_eq!(role_rules(Permission::EventCreate, ScopeKind::Ig), [ScopeRule::Everywhere, ScopeRule::Assigned]);
/// ```
pub fn role_rules(permission: Permission, scope: ScopeKind) -> Vec<ScopeRule> {
    if permission.rule().sensitive && scope != ScopeKind::None {
        Vec::new()
    } else {
        ScopeRule::allowed(permission, scope)
    }
}

/// The rules a direct grant of `permission` may use: every rule some role
/// scope allows it.
///
/// ```
/// use platform::permission::{Permission, ScopeRule};
/// use roles::access::rules::direct_rules;
/// assert_eq!(direct_rules(Permission::VoucherView), [ScopeRule::Everywhere]);
/// use ScopeRule::{Assigned, Everywhere, OwnCampus, OwnDistrict, OwnZone};
/// assert_eq!(direct_rules(Permission::EventCreate), [Everywhere, Assigned, OwnCampus, OwnZone, OwnDistrict]);
/// assert_eq!(direct_rules(Permission::CampusRead), [ScopeRule::OwnCampus]);
/// ```
pub fn direct_rules(permission: Permission) -> Vec<ScopeRule> {
    let mut rules: Vec<ScopeRule> = ScopeKind::ALL.iter().flat_map(|k| ScopeRule::allowed(permission, *k)).collect();
    rules.sort();
    rules.dedup();
    rules
}

/// The refusal of giving `permission` by someone who does not hold it
/// everywhere.
pub fn escalation(permission: Permission) -> ApiError {
    ApiError::Forbidden(format!("You can only give what you hold everywhere yourself: {}.", permission.name()))
}

/// 403 unless `user` holds every one of `permissions` everywhere (rule 6),
/// decided as checks are decided.
///
/// # Errors
/// The refusal, or a failed read.
pub async fn no_escalation(perms: &Permissions, user: &AuthUser, permissions: &[Permission]) -> ApiResult<()> {
    for &permission in permissions {
        if perms.access(user, permission).await? != Access::Everywhere {
            return Err(escalation(permission));
        }
    }
    Ok(())
}

/// What a write takes away, for [`others_hold`]: a role's grant, one
/// link, one direct grant.
#[derive(Debug, Clone, Copy, Default)]
pub struct Without<'a> {
    /// A role whose grant of the permission goes.
    pub role: Option<&'a str>,
    /// A link that stops holding.
    pub link: Option<&'a str>,
    /// A direct grant that goes.
    pub direct: Option<&'a str>,
}

/// Whether an active account still holds `permission` for good (a link or
/// direct grant without an end date) through the grant tables once
/// `without` is gone: a holder whose time runs out tomorrow does not keep
/// the permission held. Both reads lock what they find, so they see the
/// latest committed rows, not the transaction's snapshot.
///
/// # Errors
/// A failed query.
pub async fn others_hold(
    conn: &mut MySqlConnection,
    permission: Permission,
    without: Without<'_>,
) -> sqlx::Result<bool> {
    let through_role = format!(
        "SELECT l.id FROM role_grant g JOIN user_role_link l ON l.role_id = g.role_id JOIN `user` u ON u.id = l.user_id \
         WHERE g.permission = ? AND g.role_id <> ? AND l.id <> ? AND l.expires_at IS NULL AND {} AND {} \
         LIMIT 1 FOR SHARE OF l",
        platform::held_link!("l"),
        platform::active_user!()
    );
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(through_role))
        .bind(permission.name())
        .bind(without.role.unwrap_or(""))
        .bind(without.link.unwrap_or(""))
        .fetch_optional(&mut *conn)
        .await?;
    if found.is_some() {
        return Ok(true);
    }
    let direct = format!(
        "SELECT d.id FROM user_grant d JOIN `user` u ON u.id = d.user_id WHERE d.permission = ? AND d.id <> ? \
         AND d.expires_at IS NULL AND {} LIMIT 1 FOR SHARE OF d",
        platform::active_user!()
    );
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(direct))
        .bind(permission.name())
        .bind(without.direct.unwrap_or(""))
        .fetch_optional(conn)
        .await?;
    Ok(found.is_some())
}

/// Locks the `role_grant` rows, then the `user_grant` rows, of each
/// [`PROTECTED`] permission among `permissions`, always in [`PROTECTED`]
/// order. Every write that may take a holder away takes this lock after the
/// role row and before the link or direct grant it changes, so two removals
/// of the last two holders queue here instead of each locking its own row
/// and then waiting for the other's. Both tables are locked because
/// connections run at READ COMMITTED (no gap locks): when no role grants
/// the permission, its direct grants are the rows two removals meet on.
///
/// # Errors
/// A failed query.
pub async fn guard(conn: &mut MySqlConnection, permissions: &[Permission]) -> sqlx::Result<()> {
    for permission in PROTECTED.iter().filter(|p| permissions.contains(p)) {
        for sql in [
            "SELECT id FROM role_grant WHERE permission = ? FOR UPDATE",
            "SELECT id FROM user_grant WHERE permission = ? FOR UPDATE",
        ] {
            sqlx::query(sql).bind(permission.name()).execute(&mut *conn).await?;
        }
    }
    Ok(())
}

/// 400 when taking away `removed` (with `without`) leaves a
/// [`PROTECTED`] permission without a holder (rule 7). It takes the
/// [`guard`] first (a no-op when the caller already holds it), so the
/// second of two racing removals sees the first.
///
/// # Errors
/// The refusal, or a failed query.
pub async fn keep_holders(conn: &mut MySqlConnection, removed: &[Permission], without: Without<'_>) -> ApiResult<()> {
    guard(&mut *conn, removed).await?;
    for &permission in PROTECTED.iter().filter(|p| removed.contains(p)) {
        if !others_hold(conn, permission, without).await? {
            return Err(ApiError::bad(format!(
                "No one else would hold {} without an end date. Give it to someone else first.",
                permission.name()
            )));
        }
    }
    Ok(())
}

/// 403 [`SYSTEM_ROLE`] when `row` is a system role and `user` does not
/// hold `role.manage` everywhere (the old roles page's permission).
///
/// # Errors
/// The refusal, or a failed read.
pub async fn system_role(perms: &Permissions, user: &AuthUser, row: &RoleRow) -> ApiResult<()> {
    if row.is_system() && perms.access(user, Permission::RoleManage).await? != Access::Everywhere {
        return Err(ApiError::Forbidden(SYSTEM_ROLE.to_owned()));
    }
    Ok(())
}

/// An optional expiry from the body's `expires_at`: an RFC 3339 time, or a
/// date and time without a zone read as UTC; it must be after `now`.
///
/// ```
/// use roles::access::rules::expiry;
/// use serde_json::json;
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(12, 0, 0).unwrap();
/// let t = |h| chrono::NaiveDate::from_ymd_opt(2026, 12, 28).unwrap().and_hms_opt(h, 0, 0).unwrap();
/// assert_eq!(expiry(None, now), Ok(None));
/// assert_eq!(expiry(Some(&json!(null)), now), Ok(None));
/// assert_eq!(expiry(Some(&json!("2026-12-28T10:00:00Z")), now), Ok(Some(t(10))));
/// assert_eq!(expiry(Some(&json!("2026-12-28T15:30:00+05:30")), now), Ok(Some(t(10))));
/// assert_eq!(expiry(Some(&json!("2026-12-28T10:00")), now), Ok(Some(t(10))));
/// assert_eq!(expiry(Some(&json!("2026-12-26T10:00:00Z")), now), Err("The expiry must be in the future."));
/// assert_eq!(expiry(Some(&json!("2026-12-27T12:00:00Z")), now), Err("The expiry must be in the future."));
/// assert_eq!(expiry(Some(&json!("tomorrow")), now), Err("Enter a date and time such as 2027-01-31T18:30:00Z."));
/// assert_eq!(expiry(Some(&json!(5)), now), Err("Enter a date and time such as 2027-01-31T18:30:00Z."));
/// ```
///
/// # Errors
/// [`BAD_TIME`] or [`PAST`].
pub fn expiry(value: Option<&Value>, now: NaiveDateTime) -> Result<Option<NaiveDateTime>, &'static str> {
    let Some(value) = value.filter(|v| !v.is_null()) else { return Ok(None) };
    let text = value.as_str().map(str::trim).ok_or(BAD_TIME)?;
    let at = DateTime::parse_from_rfc3339(text)
        .map(|t| t.naive_utc())
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f"))
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M"))
        .map_err(|_| BAD_TIME)?;
    let at = platform::time::whole_second(at);
    if at <= now { Err(PAST) } else { Ok(Some(at)) }
}
