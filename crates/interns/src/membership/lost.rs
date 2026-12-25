//! What taking an intern role away through another route does to the
//! membership (Django `deactivate_members`, `record_lead_removed`, called
//! from the role and user routes after they delete links).

use platform::permission::role;
use serde_json::json;
use sqlx::MySqlConnection;

use super::rows::{self, Entry};
use super::{By, Changed, EXIT_REASON_ROLE_REMOVED};
use crate::member;
use crate::model::INACTIVE;

/// The titles of `removed` the user no longer holds (Intern first).
///
/// ```
/// use interns::membership::lost_titles;
/// assert_eq!(lost_titles(&["Intern Lead", "Intern"], &[]), ["Intern", "Intern Lead"]);
/// assert_eq!(lost_titles(&["Intern"], &["Intern"]), Vec::<&str>::new());
/// assert_eq!(lost_titles(&["Admins", "Intern Lead"], &["Intern"]), ["Intern Lead"]);
/// ```
pub fn lost_titles(removed: &[&str], held: &[&str]) -> Vec<&'static str> {
    [role::INTERN, role::INTERN_LEAD].into_iter().filter(|t| removed.contains(t) && !held.contains(t)).collect()
}

/// The cleanup after the caller deleted the user's links of `removed`, in
/// its transaction with the user row locked. Losing Intern ends the current
/// membership ("Intern role removed", DEACTIVATED) and takes Intern Lead
/// too; losing only Intern Lead records LEAD_REMOVED. A title still held
/// through another verified link is not lost. The returned [`Changed`]
/// names the extra links removed here; sync it after the commit.
///
/// # Errors
/// A failed query.
pub async fn on_roles_lost(
    conn: &mut MySqlConnection,
    by: &By<'_>,
    user_id: &str,
    removed: &[&str],
) -> sqlx::Result<Changed> {
    let mut changed = Changed::default();
    if lost_titles(removed, &[]).is_empty() {
        return Ok(changed);
    }
    let lost = lost_titles(removed, &rows::held(conn, user_id).await?);
    if lost.is_empty() {
        return Ok(changed);
    }
    let link = member::current_locked(conn, user_id).await?;
    if lost.contains(&role::INTERN) {
        if let Some(link) = &link {
            rows::end(conn, by, link, EXIT_REASON_ROLE_REMOVED).await?;
            let old = json!({"status": link.intern_status, "is_current": true});
            let new = json!({"status": INACTIVE, "is_current": false});
            let entry =
                Entry { action: "DEACTIVATED", old: Some(old), new: Some(new), reason: Some(EXIT_REASON_ROLE_REMOVED) };
            rows::history(conn, by, link, entry).await?;
        }
        rows::revoke(conn, user_id, &[role::INTERN_LEAD], &mut changed).await?;
    } else if let Some(link) = &link {
        let (old, new) = (json!({"is_lead": true}), json!({"is_lead": false}));
        rows::history(conn, by, link, Entry { action: "LEAD_REMOVED", old: Some(old), new: Some(new), reason: None })
            .await?;
    }
    Ok(changed)
}
