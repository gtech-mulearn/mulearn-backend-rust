//! The three roles an interest group brings (Django's create): its member
//! label, titled like the group; `"{code} CampusIGLead"`; and
//! `"{code} IGLead"`.
//!
//! Django looked each title up with `get_or_create`, through the case- and
//! accent-folding collation, so a group named like an existing role adopted
//! that role (W2-IGA-41). Here the member label is taken only when the role
//! of that title is one: not an execom role, described "… Interest Group
//! Member", not a fixed title (the rule `profile::interests` reads labels
//! by). A name that folds to a fixed title or to another role is refused.

use platform::ApiError;
use platform::permission::role;
use platform::search::fold;
use platform::time::now_micros;
use sqlx::MySqlConnection;

/// One role of a group: title, description, execom flag.
#[derive(Debug, PartialEq, Eq)]
pub struct GroupRole {
    /// Title.
    pub title: String,
    /// Description, as Django wrote it.
    pub description: String,
    /// `is_execom_role`.
    pub execom: bool,
}

/// The roles of group `name` with code `code`, in Django's order.
///
/// ```
/// let roles = groups::roles::of("Web Development", "WEB");
/// let titles: Vec<&str> = roles.iter().map(|r| r.title.as_str()).collect();
/// assert_eq!(titles, ["Web Development", "WEB CampusIGLead", "WEB IGLead"]);
/// assert_eq!(roles[0].description, "Web Development Interest Group Member");
/// assert_eq!(roles.iter().map(|r| r.execom).collect::<Vec<_>>(), [false, true, false]);
/// ```
pub fn of(name: &str, code: &str) -> [GroupRole; 3] {
    let role = |title: String, what: &str, execom| GroupRole {
        title,
        description: format!("{name} Interest Group {what}"),
        execom,
    };
    [
        role(name.to_owned(), "Member", false),
        role(format!("{code}{}", role::IG_CAMPUS_LEAD_SUFFIX), "Campus Lead", true),
        role(format!("{code}{}", role::PER_IG_LEAD_SUFFIX), "Lead", false),
    ]
}

/// Whether `name` folds to a fixed role title.
///
/// ```
/// use groups::roles::is_fixed;
/// assert!(is_fixed("admins") && is_fixed("ÄDMINS") && is_fixed("Campus Lead"));
/// assert!(!is_fixed("Artificial Intelligence"));
/// ```
pub fn is_fixed(name: &str) -> bool {
    let name = fold(name);
    role::FIXED.iter().any(|t| fold(t) == name)
}

/// The title endings that give a role's holders a lead's powers.
const LEAD_SUFFIXES: [&str; 5] = [
    role::PER_IG_LEAD_SUFFIX,
    role::LEGACY_IG_CAMPUS_LEAD_SUFFIX,
    role::IG_CAMPUS_LEAD_SUFFIX,
    role::IG_CAMPUS_COLEAD_SUFFIX,
    role::CLUSTER_LEAD_SUFFIX,
];

/// Whether `name` ends like a lead's title: its last word, folded, is the
/// last word of a lead suffix, whatever the spaces before it.
///
/// ```
/// use groups::roles::is_lead_like;
/// assert!(is_lead_like("ZZ IGLead") && is_lead_like("Coder  ClusterIGLead") && is_lead_like("x campuslead"));
/// assert!(is_lead_like("WEB CampusIGCoLead") && is_lead_like("Web\u{a0}CAMPUSIGLEAD") && is_lead_like("IGLead"));
/// assert!(!is_lead_like("Big Lead") && !is_lead_like("IGLead Club") && !is_lead_like("") && !is_lead_like("ZZIGLead"));
/// ```
pub fn is_lead_like(name: &str) -> bool {
    let Some(last) = name.split_whitespace().next_back() else { return false };
    let last = fold(last);
    LEAD_SUFFIXES.iter().any(|suffix| fold(suffix.trim()) == last)
}

/// The text when a group's name ends like a lead's title.
pub fn lead_like(name: &str) -> String {
    format!("The name '{name}' ends like a lead role's title. Choose another name.")
}

/// The text when a group's name would take over another role.
pub fn name_taken(name: &str) -> String {
    format!("The name '{name}' is already used by a role. Choose another name.")
}

/// Whether a role row is a member label.
pub(crate) fn is_label(execom: bool, title: &str, description: Option<&str>) -> bool {
    !execom && !is_fixed(title) && description.is_some_and(|d| d.ends_with(" Interest Group Member"))
}

/// Refuses `name` when it ends like a lead's title (400, [`lead_like`]), or
/// folds to a fixed title or to a role that is not a member label (400,
/// [`name_taken`]).
///
/// # Errors
/// The refusal, or a failed query.
pub async fn check_name(conn: &mut MySqlConnection, name: &str) -> Result<(), ApiError> {
    if is_lead_like(name) {
        return Err(ApiError::bad(lead_like(name)));
    }
    if is_fixed(name) {
        return Err(ApiError::bad(name_taken(name)));
    }
    let rows: Vec<(bool, String, Option<String>)> =
        sqlx::query_as("SELECT is_execom_role, title, description FROM role WHERE title = ?")
            .bind(name)
            .fetch_all(&mut *conn)
            .await?;
    if rows.iter().any(|(execom, title, description)| !is_label(*execom, title, description.as_deref())) {
        return Err(ApiError::bad(name_taken(name)));
    }
    Ok(())
}

/// Creates the group's roles that do not exist yet, as `actor`; returns
/// whether any was created (the group's first activation). The caller holds
/// the group's row lock.
///
/// # Errors
/// [`check_name`]'s refusal, a role written meanwhile by a racing write
/// ([`crate::write::RACED`]), or a failed query.
pub async fn ensure(conn: &mut MySqlConnection, name: &str, code: &str, actor: &str) -> Result<bool, ApiError> {
    check_name(conn, name).await?;
    let mut created = false;
    for r in of(name, code) {
        created |= find_or_create(conn, &r, actor).await.map_err(crate::write::unique)?.1;
    }
    Ok(created)
}

/// The id of the role titled `role.title` (the first by id), created from
/// `role` when there is none; and whether it was created.
///
/// # Errors
/// A failed query, such as a duplicate title written meanwhile.
pub async fn find_or_create(conn: &mut MySqlConnection, role: &GroupRole, actor: &str) -> sqlx::Result<(String, bool)> {
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM role WHERE title = ? ORDER BY id LIMIT 1")
        .bind(&role.title)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(id) = found {
        return Ok((id, false));
    }
    let (id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
    sqlx::query(
        "INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at, is_execom_role)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&role.title)
    .bind(&role.description)
    .bind(actor)
    .bind(now)
    .bind(actor)
    .bind(now)
    .bind(role.execom)
    .execute(&mut *conn)
    .await?;
    Ok((id, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_member_roles_are_labels() {
        assert!(is_label(false, "Web", Some("Web Interest Group Member")));
        assert!(!is_label(true, "Web", Some("Web Interest Group Member")), "execom");
        assert!(!is_label(false, "Web", Some("Web lead")), "described otherwise");
        assert!(!is_label(false, "Web", None));
        assert!(!is_label(false, "Mentor", Some("Mentor Interest Group Member")), "a fixed title");
    }

    #[test]
    fn the_refusal_names_the_name() {
        assert_eq!(name_taken("Admins"), "The name 'Admins' is already used by a role. Choose another name.");
    }
}
