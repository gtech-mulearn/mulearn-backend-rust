//! Lead promotion and removal, and deactivation (Django `promote_to_lead`,
//! `remove_lead`, `deactivate_membership`, `deactivate_members`).

use platform::db::{NO_USER, lock_user};
use platform::permission::role;
use serde_json::json;
use sqlx::{MySql, Transaction};

use super::rows::{self, Entry};
use super::{By, Changed, Error, refused};
use crate::member::{self, Link};
use crate::model::{INACTIVE, NOT_ACTIVE};

/// Locks the user and their membership rows; their current row.
async fn locked(tx: &mut Transaction<'_, MySql>, user_id: &str) -> Result<Option<Link>, Error> {
    if !lock_user(tx, user_id).await?.is_active() {
        return refused(NO_USER);
    }
    Ok(member::current_locked(tx, user_id).await?)
}

/// `promote_to_lead`: makes the member a Lead of the team they are in
/// (Intern Lead, and Intern if it is missing); the row is not touched.
/// Records LEAD_ADDED when they were not a Lead.
///
/// # Errors
/// [`Error::Refused`] for no current row or an INACTIVE one, or a failed query.
pub async fn promote(tx: &mut Transaction<'_, MySql>, by: &By<'_>, user_id: &str) -> Result<Changed, Error> {
    let Some(link) = locked(tx, user_id).await? else { return refused(NOT_ACTIVE) };
    if link.intern_status == INACTIVE {
        return refused("Reactivate this intern before making them a Lead.");
    }
    let conn = &mut **tx;
    let was_lead = rows::held(conn, user_id).await?.contains(&role::INTERN_LEAD);
    let mut changed = Changed::default();
    rows::grant(conn, by, user_id, &[role::INTERN, role::INTERN_LEAD], &mut changed).await?;
    if !was_lead {
        let (old, new) = (json!({"is_lead": false}), json!({"is_lead": true}));
        rows::history(conn, by, &link, Entry { action: "LEAD_ADDED", old: Some(old), new: Some(new), reason: None })
            .await?;
    }
    Ok(changed)
}

/// `remove_lead`: takes Intern Lead away (they stay an intern). Records
/// LEAD_REMOVED on their current row when they held it; nothing happens for
/// someone with no Lead link.
///
/// # Errors
/// [`Error::Refused`] for a missing or suspended user, or a failed query.
pub async fn remove_lead(tx: &mut Transaction<'_, MySql>, by: &By<'_>, user_id: &str) -> Result<Changed, Error> {
    let link = locked(tx, user_id).await?;
    let conn = &mut **tx;
    let was_lead = rows::held(conn, user_id).await?.contains(&role::INTERN_LEAD);
    let mut changed = Changed::default();
    rows::revoke(conn, user_id, &[role::INTERN_LEAD], &mut changed).await?;
    if let Some(link) = link.filter(|_| was_lead) {
        let (old, new) = (json!({"is_lead": true}), json!({"is_lead": false}));
        rows::history(conn, by, &link, Entry { action: "LEAD_REMOVED", old: Some(old), new: Some(new), reason: None })
            .await?;
    }
    Ok(changed)
}

/// `deactivate_membership`: removes the person from the program. Their
/// current row ends (INACTIVE, `exit_reason`), Intern and Intern Lead go,
/// and DEACTIVATED is recorded. Without a current row only the links go, so
/// no member role outlives its membership.
///
/// # Errors
/// [`Error::Refused`] for a missing or suspended user, or a failed query.
pub async fn deactivate(
    tx: &mut Transaction<'_, MySql>,
    by: &By<'_>,
    user_id: &str,
    exit_reason: &str,
) -> Result<Changed, Error> {
    let link = locked(tx, user_id).await?;
    let conn = &mut **tx;
    if let Some(link) = &link {
        rows::end(conn, by, link, exit_reason).await?;
    }
    let mut changed = Changed::default();
    rows::revoke(conn, user_id, &[role::INTERN, role::INTERN_LEAD], &mut changed).await?;
    if let Some(link) = &link {
        let old = json!({"status": link.intern_status, "is_current": true});
        let new = json!({"status": INACTIVE, "is_current": false});
        let entry = Entry { action: "DEACTIVATED", old: Some(old), new: Some(new), reason: Some(exit_reason) };
        rows::history(conn, by, link, entry).await?;
    }
    Ok(changed)
}
