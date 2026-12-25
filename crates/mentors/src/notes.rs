//! The plain notifications of the mentor routes (Django
//! `NotificationUtils.insert_notification` calls in mentor_views.py,
//! serializers.py and `dash_mentor_helper.notify_admins_company_mentor_decision`,
//! `notify_ig_leads`).
//!
//! They are written in the route's transaction through the notify outbox,
//! so a failed write rolls the change back with them. Admins and IG leads
//! are the holders of verified, active, unrevoked links (W4-MEN-32).

use notify::dispatch::Outbox;
use notify::write::Note;
use platform::permission::role;
use platform::sql::fetch_in;
use sqlx::MySqlConnection;

/// The active users holding a verified Admin link, `except` left out.
///
/// # Errors
/// A failed query.
pub async fn admins(conn: &mut MySqlConnection, except: Option<&str>) -> sqlx::Result<Vec<String>> {
    let sql = concat!(
        "SELECT DISTINCT u.id FROM user_role_link l JOIN role r ON r.id = l.role_id JOIN `user` u ON u.id = l.user_id ",
        "WHERE r.title = ? AND ",
        platform::held_link!("l"),
        " AND ",
        platform::active_user!(),
        " AND NOT (u.id <=> ?) ORDER BY u.id"
    );
    let rows: Vec<(String,)> = sqlx::query_as(sql).bind(role::ADMINS).bind(except).fetch_all(conn).await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// The leads of each interest group in `ig_ids` (`{code} IGLead` holders),
/// as `(group name, lead id)` pairs, in one query.
///
/// # Errors
/// A failed query.
pub async fn ig_leads(conn: &mut MySqlConnection, ig_ids: &[String]) -> sqlx::Result<Vec<(String, String)>> {
    let sql = concat!(
        "SELECT ig.name, u.id FROM interest_group ig JOIN role r ON r.title = CONCAT(ig.code, ' IGLead') ",
        "JOIN user_role_link l ON l.role_id = r.id JOIN `user` u ON u.id = l.user_id WHERE ",
        platform::held_link!("l"),
        " AND ",
        platform::active_user!(),
        " AND ig.id IN ({ids}) ORDER BY ig.name, u.id"
    );
    fetch_in(conn, sql, &[], &crate::model::distinct_ids(ig_ids)).await
}

/// Python `str.title()`: each run of letters starts upper case, the rest
/// lower case.
///
/// ```
/// assert_eq!(mentors::notes::py_title("approved (via nomination)"), "Approved (Via Nomination)");
/// ```
pub fn py_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_letter = false;
    for c in text.chars() {
        if after_letter {
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_uppercase());
        }
        after_letter = c.is_alphabetic();
    }
    out
}

/// The owner of the verified company of `org_id`, if there is one
/// (`Company.objects.get(org=org, status="verified").company_user`).
///
/// # Errors
/// A failed query.
pub async fn company_owner(conn: &mut MySqlConnection, org_id: Option<&str>) -> sqlx::Result<Option<String>> {
    let Some(org_id) = org_id else { return Ok(None) };
    sqlx::query_scalar(
        "SELECT company_user_id FROM company WHERE org_id = ? AND status = 'verified' ORDER BY created_at, id LIMIT 1",
    )
    .bind(org_id)
    .fetch_optional(conn)
    .await
}

/// Writes `note` to each of `to`.
///
/// # Errors
/// A failed write.
pub async fn send(out: &mut Outbox, conn: &mut MySqlConnection, to: &[String], note: &Note<'_>) -> sqlx::Result<()> {
    if to.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = to.iter().map(String::as_str).collect();
    out.personal(conn, &ids, note).await?;
    Ok(())
}

/// `notify_admins_company_mentor_decision`: every Admin learns that `actor`
/// decided `applicant`'s company-mentor application (`outcome`, e.g.
/// "approved").
///
/// # Errors
/// A failed query or write.
pub async fn company_decision(
    out: &mut Outbox,
    conn: &mut MySqlConnection,
    actor: (&str, &str),
    applicant: &str,
    outcome: &str,
) -> sqlx::Result<()> {
    let (actor_id, actor_name) = actor;
    let to = admins(conn, None).await?;
    let title = format!("Company Mentor {}", py_title(outcome));
    let description = format!("{actor_name} {outcome} the company-mentor application for {applicant}.");
    let note = Note { title: &title, description: &description, button: Some("View"), url: None, created_by: actor_id };
    send(out, conn, &to, &note).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_case_follows_python() {
        assert_eq!(py_title("rejected"), "Rejected");
        assert_eq!(py_title("hELLO wORLD"), "Hello World");
        assert_eq!(py_title("it's"), "It'S");
        assert_eq!(py_title(""), "");
    }
}
