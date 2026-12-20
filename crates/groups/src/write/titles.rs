//! The role titles a group's name and code are written into, kept in step
//! with the group: its member label (titled like the group), the three
//! code roles (`"{code} CampusIGLead"`, `"{code} CampusIGCoLead"`,
//! `"{code} IGLead"`) and the campus role catalog's rows for the two campus
//! titles (Django's PUT `ig/{pk}/`).
//!
//! Django renamed them only on PUT, after the group was saved, so a rename
//! through PATCH orphaned them (W2-IGA-5) and a failure halfway left them
//! split (W2-IGA-8); a delete left the co-lead role and the catalog rows
//! behind (W2-IGA-9). Here every rename and delete runs in the group's
//! transaction. Only a real member label is renamed (W2-IGA-41), and a
//! new name or code whose titles another role already holds is refused
//! (a change of case alone is the group's own titles).

use platform::ApiError;
use platform::bind_args;
use platform::permission::role;
use platform::sql::{Arg, marks, query_as_in, query_in};
use platform::time::now_micros;
use sqlx::MySqlConnection;

use crate::roles;

/// The code roles: title suffix and what the description calls it.
const CODE_ROLES: [(&str, &str); 3] = [
    (role::IG_CAMPUS_LEAD_SUFFIX, "Campus Lead"),
    (role::IG_CAMPUS_COLEAD_SUFFIX, "Campus Co-Lead"),
    (role::PER_IG_LEAD_SUFFIX, "Lead"),
];

/// The titles of a code's roles, in [`CODE_ROLES`] order.
///
/// ```
/// assert_eq!(groups::write::titles::code_titles("AI"), ["AI CampusIGLead", "AI CampusIGCoLead", "AI IGLead"]);
/// ```
pub fn code_titles(code: &str) -> [String; 3] {
    CODE_ROLES.map(|(suffix, _)| format!("{code}{suffix}"))
}

/// The refusal of a code whose titles another role holds.
pub fn code_taken(code: &str) -> String {
    format!("The code '{code}' is already used by a role. Choose another code.")
}

/// The id of the group's member label: the first role titled `name` that is
/// a label ([`roles::is_label`]).
async fn label(conn: &mut MySqlConnection, name: &str) -> sqlx::Result<Option<String>> {
    let rows: Vec<(String, bool, String, Option<String>)> =
        sqlx::query_as("SELECT id, is_execom_role, title, description FROM role WHERE title = ? ORDER BY id")
            .bind(name)
            .fetch_all(conn)
            .await?;
    Ok(rows.into_iter().find(|(_, x, t, d)| roles::is_label(*x, t, d.as_deref())).map(|(id, ..)| id))
}

/// The users holding any of the group's titles: its member label and its
/// code roles. Their cached roles go stale when the titles change.
///
/// # Errors
/// A failed query.
pub async fn holders(conn: &mut MySqlConnection, name: &str, code: &str) -> sqlx::Result<Vec<String>> {
    let titles: Vec<String> = std::iter::once(name.to_owned()).chain(code_titles(code)).collect();
    let rows: Vec<(String,)> = query_as_in(
        "SELECT DISTINCT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE r.title IN ({ids})",
        &[],
        &titles,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(|(u,)| u).collect())
}

/// Renames the group's roles from (`old_name`, `old_code`) to (`name`,
/// `code`) and rewrites their descriptions.
///
/// # Errors
/// A new name or code another role holds, or a failed query.
pub async fn rename(
    conn: &mut MySqlConnection,
    (old_name, old_code): (&str, &str),
    (name, code): (&str, &str),
    actor: &str,
) -> Result<(), ApiError> {
    let now = now_micros();
    let label_id = label(&mut *conn, old_name).await?;
    if name != old_name {
        roles::check_name(&mut *conn, name).await?;
        // Another label of that title (one Django's renames orphaned) would
        // clash with this group's own on the unique title.
        if let Some(id) = &label_id {
            let (others,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM role WHERE title = ? AND id <> ?")
                .bind(name)
                .bind(id)
                .fetch_one(&mut *conn)
                .await?;
            if others > 0 {
                return Err(ApiError::bad(roles::name_taken(name)));
            }
        }
    }
    if let Some(id) = &label_id {
        sqlx::query("UPDATE role SET title = ?, description = ?, updated_by = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(format!("{name} Interest Group Member"))
            .bind(actor)
            .bind(now)
            .bind(id)
            .execute(&mut *conn)
            .await
            .map_err(super::unique)?;
    }
    let (old, new) = (code_titles(old_code), code_titles(code));
    if code != old_code {
        let sql = format!("SELECT COUNT(*) FROM role WHERE title IN ({0}) AND NOT title IN ({0})", marks(new.len()));
        let (held,): (i64,) =
            bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), new.iter().chain(&old).map(|t| Arg::Str(t.clone())))
                .fetch_one(&mut *conn)
                .await?;
        if held > 0 {
            return Err(ApiError::bad(code_taken(code)));
        }
    }
    for ((from, to), (_, what)) in old.iter().zip(&new).zip(CODE_ROLES) {
        sqlx::query("UPDATE role SET title = ?, description = ?, updated_by = ?, updated_at = ? WHERE title = ?")
            .bind(to)
            .bind(format!("{name} Interest Group {what}"))
            .bind(actor)
            .bind(now)
            .bind(from)
            .execute(&mut *conn)
            .await
            .map_err(super::unique)?;
    }
    if code != old_code {
        for (from, to) in old.iter().zip(&new).take(2) {
            rename_catalog(conn, from, to, actor).await?;
        }
    }
    Ok(())
}

/// Renames a campus role catalog row; a stale row is dropped when the new
/// title already has another one (the catalog's titles are unique; a change
/// of case alone renames the row itself).
async fn rename_catalog(conn: &mut MySqlConnection, from: &str, to: &str, actor: &str) -> sqlx::Result<()> {
    let taken: Option<String> =
        sqlx::query_scalar("SELECT id FROM campus_execom_role WHERE title = ? AND NOT title = ? LIMIT 1")
            .bind(to)
            .bind(from)
            .fetch_optional(&mut *conn)
            .await?;
    if taken.is_some() {
        sqlx::query("DELETE FROM campus_execom_role WHERE title = ?").bind(from).execute(conn).await?;
        return Ok(());
    }
    sqlx::query("UPDATE campus_execom_role SET title = ?, updated_by = ?, updated_at = ? WHERE title = ?")
        .bind(to)
        .bind(actor)
        .bind(now_micros())
        .bind(from)
        .execute(conn)
        .await
        .map(|_| ())
}

/// Deletes the group's roles (their holders' links go with them) and its
/// campus catalog rows.
///
/// # Errors
/// A failed query.
pub async fn remove(conn: &mut MySqlConnection, name: &str, code: &str) -> sqlx::Result<()> {
    if let Some(id) = label(&mut *conn, name).await? {
        sqlx::query("DELETE FROM role WHERE id = ?").bind(id).execute(&mut *conn).await?;
    }
    let titles = code_titles(code);
    query_in("DELETE FROM role WHERE title IN ({ids})", &[], &titles).execute(&mut *conn).await?;
    query_in("DELETE FROM campus_execom_role WHERE title IN ({ids})", &[], &titles[..2]).execute(conn).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_roles_are_described_after_the_group() {
        assert_eq!(code_titles("WEB")[1], "WEB CampusIGCoLead");
        assert_eq!(CODE_ROLES.map(|(_, what)| what), ["Campus Lead", "Campus Co-Lead", "Lead"]);
        assert_eq!(code_taken("AI"), "The code 'AI' is already used by a role. Choose another code.");
    }
}
