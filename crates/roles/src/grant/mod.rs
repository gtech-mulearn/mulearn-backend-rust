//! The one dispatcher every role grant and single removal goes through
//! (owner ruling, wave 4c): it routes by role title.
//!
//! | Title | Grant | Removal |
//! |---|---|---|
//! | `Intern`, `Intern Lead` | `interns::membership` (team, tenure, history) | `interns::membership::on_roles_lost` |
//! | `Mentor` | `mentors::grant` (application, grant, profile, link) | `mentors::revoke` for each approval |
//! | `Company` | `companies::lifecycle::roles::grant` (company, organisation, link) | `companies::lifecycle::roles::revoke` |
//! | any other | [`hold`]: a verified, active global link | the link is deleted |
//!
//! No route writes a link for the first three by itself. An existing
//! global link is verified and reactivated (W3-ROL-7). Every grant and
//! removal writes an audit row (W3-ROL-23); after the commit the people's
//! cached roles are cleared and Discord hears of each change (F-Q10,
//! W3-ROL-12).

pub mod excel;
pub mod many;
pub mod mentor;
pub mod single;

use chrono::{NaiveDate, NaiveDateTime};
use platform::audit::{self, Action, Entry};
use platform::permission::role;
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// An unknown or suspended user.
pub const NO_USER: &str = "No user with this id.";

/// How a role is granted and removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// `Intern` or `Intern Lead`: team membership.
    Member,
    /// `Mentor`: an approved application.
    Mentor,
    /// `Company`: a verified company.
    Company,
    /// Any other role: the link alone.
    Plain,
}

/// The flow of the role titled `title`.
///
/// ```
/// use roles::grant::{Flow, flow};
/// assert_eq!(flow("Intern Lead"), Flow::Member);
/// assert_eq!(flow("Mentor"), Flow::Mentor);
/// assert_eq!(flow("Company"), Flow::Company);
/// assert_eq!(flow("Student"), Flow::Plain);
/// ```
pub fn flow(title: &str) -> Flow {
    match title {
        role::INTERN | role::INTERN_LEAD => Flow::Member,
        role::MENTOR => Flow::Mentor,
        role::COMPANY => Flow::Company,
        _ => Flow::Plain,
    }
}

/// How [`role`] reads the role row. Every grant and removal locks the user
/// rows first and the role row after them, the order of every other write
/// that links a user to a role (its foreign key takes a shared lock on the
/// role), so the writes queue instead of deadlocking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    /// No lock: the title, to check the request before any lock is taken.
    Read,
    /// Shared: a rename or delete of the role waits.
    Share,
    /// Exclusive: the removals of the role queue too (the Admin floor
    /// counts the other holders).
    Update,
}

impl Lock {
    /// The read of `(id, title)` with this lock.
    ///
    /// ```
    /// use roles::grant::Lock;
    /// assert!(!Lock::Read.sql().contains(" FOR "));
    /// assert!(Lock::Share.sql().ends_with("FOR SHARE"));
    /// assert!(Lock::Update.sql().ends_with("FOR UPDATE"));
    /// ```
    #[must_use]
    pub const fn sql(self) -> &'static str {
        match self {
            Self::Read => "SELECT id, title FROM role WHERE id = ?",
            Self::Share => "SELECT id, title FROM role WHERE id = ? FOR SHARE",
            Self::Update => "SELECT id, title FROM role WHERE id = ? FOR UPDATE",
        }
    }
}

/// The role `id`: `(id, title)`, read with `lock`.
///
/// # Errors
/// A failed query.
pub async fn role(conn: &mut MySqlConnection, id: &str, lock: Lock) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as(lock.sql()).bind(id).fetch_optional(conn).await
}

/// Locks the user `id` names and returns its stored id; none for an
/// unknown, suspended or erased account.
///
/// # Errors
/// A failed query.
pub async fn lock_active(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<String>> {
    let sql = concat!("SELECT u.id FROM `user` u WHERE u.id = ? AND ", platform::active_user!(), " FOR UPDATE");
    sqlx::query_scalar(sql).bind(id.trim()).fetch_optional(conn).await
}

/// Gives `user_id` a verified, active global link to `role_id`; an
/// existing global link is repaired (W3-ROL-7). Returns the link id and
/// whether it was created.
///
/// # Errors
/// A failed query.
pub async fn hold(
    conn: &mut MySqlConnection,
    user_id: &str,
    role_id: &str,
    actor: &str,
) -> sqlx::Result<(String, bool)> {
    hold_in(conn, &Hold { user: user_id, role: role_id, ig: None, actor, expires: None }).await
}

/// A link [`hold_in`] makes or repairs.
#[derive(Debug, Clone, Copy)]
pub struct Hold<'a> {
    /// The person.
    pub user: &'a str,
    /// The role.
    pub role: &'a str,
    /// The interest group; `None` for a global link.
    pub ig: Option<&'a str>,
    /// Who gives it (`created_by` of a new link, `assigned_by` of both).
    pub actor: &'a str,
    /// When it ends; `None` for never.
    pub expires: Option<NaiveDateTime>,
}

/// Gives `h.user` a verified, active link to `h.role` in `h.ig`, stamped
/// with who gave it and when it ends; an existing link of the same person,
/// role and group is revived (W3-ROL-7). Returns the link id and whether it
/// was created.
///
/// # Errors
/// A failed query.
pub async fn hold_in(conn: &mut MySqlConnection, h: &Hold<'_>) -> sqlx::Result<(String, bool)> {
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT id FROM user_role_link WHERE user_id = ? AND role_id = ? AND ig_id <=> ? ORDER BY id LIMIT 1 FOR UPDATE",
    )
    .bind(h.user)
    .bind(h.role)
    .bind(h.ig)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        sqlx::query(concat!("UPDATE user_role_link SET ", platform::revive_link!(), ", assigned_by = ? WHERE id = ?"))
            .bind(h.actor)
            .bind(&id)
            .execute(&mut *conn)
            .await?;
        if h.expires.is_some() {
            sqlx::query("UPDATE user_role_link SET expires_at = ? WHERE id = ?")
                .bind(h.expires)
                .bind(&id)
                .execute(conn)
                .await?;
        }
        return Ok((id, false));
    }
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, ig_id, verified, created_by, created_at, is_active, is_primary, \
         assigned_by, expires_at) VALUES (?, ?, ?, ?, 1, ?, ?, 1, 0, ?, ?)",
    )
    .bind(&id)
    .bind(h.user)
    .bind(h.role)
    .bind(h.ig)
    .bind(h.actor)
    .bind(now_micros())
    .bind(h.actor)
    .bind(h.expires)
    .execute(conn)
    .await?;
    Ok((id, true))
}

/// The audit row of a grant (`ROLE_LINK_VERIFY`) or a removal
/// (`ROLE_LINK_DELETE`) of `title` for `user`: the link and whether it was
/// verified (a grant always leaves it verified).
///
/// ```
/// use serde_json::json;
/// let e = roles::grant::entry(true, "admin", "u", ("r", "Student"), ("l", true));
/// assert_eq!(e.action.as_str(), "ROLE_LINK_VERIFY");
/// assert_eq!((e.old_data, e.new_data), (None, Some(json!({"role_id": "r", "role": "Student", "verified": true}))));
/// let e = roles::grant::entry(false, "admin", "u", ("r", "Student"), ("l", false));
/// assert_eq!(e.action.as_str(), "ROLE_LINK_DELETE");
/// assert_eq!((e.old_data, e.new_data), (Some(json!({"role_id": "r", "role": "Student", "verified": false})), None));
/// assert_eq!((e.subject_id, e.entity_id), (Some("u"), "l"));
/// ```
pub fn entry<'a>(
    grant: bool,
    actor: &'a str,
    user: &'a str,
    (role_id, title): (&str, &str),
    (link, verified): (&'a str, bool),
) -> Entry<'a> {
    let data: Value = json!({"role_id": role_id, "role": title, "verified": verified});
    Entry {
        action: if grant { Action::RoleLinkVerify } else { Action::RoleLinkDelete },
        actor_id: actor,
        subject_id: Some(user),
        ig_id: None,
        entity_name: "user_role_link",
        entity_id: link,
        old_data: (!grant).then(|| data.clone()),
        new_data: grant.then_some(data),
        remarks: None,
    }
}

/// Writes the grant's audit row for `user_id`'s global link to the role
/// a flow wrote; nothing when it wrote none.
///
/// # Errors
/// A failed query.
pub async fn audit_grant(
    conn: &mut MySqlConnection,
    actor: &str,
    user_id: &str,
    (role_id, title): (&str, &str),
) -> sqlx::Result<()> {
    let link: Option<String> = sqlx::query_scalar(
        "SELECT id FROM user_role_link WHERE user_id = ? AND role_id = ? AND ig_id IS NULL ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .bind(role_id)
    .fetch_optional(&mut *conn)
    .await?;
    match link {
        Some(link) => audit::record(conn, entry(true, actor, user_id, (role_id, title), (&link, true))).await.map(drop),
        None => Ok(()),
    }
}

/// The refusal of a role that is never granted in bulk: `Admins` (one
/// deliberate grant at a time, D-Q4), and Mentor and Company, which need
/// their details (Django's text).
///
/// ```
/// use roles::grant::bulk_refusal;
/// assert_eq!(
///     bulk_refusal("Mentor").as_deref(),
///     Some("The 'Mentor' role cannot be bulk-assigned because it requires additional provisioning. Use POST /dashboard/roles/user-role/ instead.")
/// );
/// assert_eq!(
///     bulk_refusal("Admins").as_deref(),
///     Some("The 'Admins' role cannot be bulk-assigned. Grant it one user at a time with POST /dashboard/roles/user-role/.")
/// );
/// assert!(bulk_refusal("Company").is_some());
/// assert_eq!(bulk_refusal("Intern"), None);
/// ```
pub fn bulk_refusal(title: &str) -> Option<String> {
    match title {
        role::ADMINS => Some(format!(
            "The '{title}' role cannot be bulk-assigned. Grant it one user at a time with POST /dashboard/roles/user-role/."
        )),
        role::MENTOR | role::COMPANY => Some(format!(
            "The '{title}' role cannot be bulk-assigned because it requires additional provisioning. \
             Use POST /dashboard/roles/user-role/ instead."
        )),
        _ => None,
    }
}

/// Django's `parse_date` of a body value: a `YYYY-MM-DD` start, else
/// nothing (a bad value is dropped, not refused).
///
/// ```
/// use roles::grant::loose_date;
/// use serde_json::json;
/// let d = chrono::NaiveDate::from_ymd_opt(2026, 3, 1);
/// assert_eq!(loose_date(Some(&json!(" 2026-03-01T10:00"))), d);
/// assert_eq!(loose_date(Some(&json!("2026-3-1"))), None);
/// assert_eq!(loose_date(Some(&json!(""))), None);
/// assert_eq!(loose_date(Some(&json!(null))), None);
/// assert_eq!(loose_date(None), None);
/// ```
pub fn loose_date(value: Option<&Value>) -> Option<NaiveDate> {
    let text = platform::py::to_str(value.filter(|v| !v.is_null())?);
    let head: String = platform::py::strip(&text).chars().take(10).collect();
    let b = head.as_bytes();
    let shaped = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
    shaped.then(|| NaiveDate::parse_from_str(&head, "%Y-%m-%d").ok()).flatten()
}

/// The refusal of a removal that would break the Admin floor (W3-ROL-21):
/// the system admin keeps `Admins`, and at least two verified, active
/// Admins remain.
///
/// # Errors
/// A failed query.
pub async fn admin_floor(
    conn: &mut MySqlConnection,
    user_id: &str,
    system_admin: Option<&str>,
) -> sqlx::Result<Option<&'static str>> {
    if system_admin == Some(user_id) {
        return Ok(Some("The system admin keeps the Admins role."));
    }
    let sql = format!(
        "SELECT COUNT(DISTINCT l.user_id) FROM user_role_link l JOIN role r ON r.id = l.role_id JOIN `user` u ON u.id = l.user_id \
         WHERE r.title = ? AND l.user_id <> ? AND {} AND {}",
        platform::held_link!("l"),
        platform::active_user!()
    );
    let others: i64 =
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(role::ADMINS).bind(user_id).fetch_one(conn).await?;
    Ok((others < 2).then_some("At least two Admins must remain. Make someone else an Admin first."))
}

/// `{id, name, code}` of an intern team.
///
/// # Errors
/// A failed query.
pub async fn team_json(conn: &mut MySqlConnection, team_id: &str) -> sqlx::Result<Value> {
    let t: Option<(String, String, String)> = sqlx::query_as("SELECT id, name, code FROM intern_teams WHERE id = ?")
        .bind(team_id)
        .fetch_optional(conn)
        .await?;
    Ok(t.map_or(Value::Null, |(id, name, code)| json!({"id": id, "name": name, "code": code})))
}
