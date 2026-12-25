//! Changing a current membership (Django `ManageInternAPI.patch`,
//! `change_end_date`, `change_status`): the planned end, the status and the
//! Lead role, in that order, on the caller's transaction.

use chrono::NaiveDate;
use platform::permission::role;
use serde_json::json;
use sqlx::{MySql, MySqlConnection, Transaction};

use super::rows::{self, Entry};
use super::{By, Changed, Error, promote, refused, remove_lead};
use crate::member::{self, Link, Tenure};
use crate::model::{ACTIVE, INACTIVE, ON_LEAVE, day};

/// What a PATCH asks for; `None` = not sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    /// The new planned end.
    pub end_date: Option<NaiveDate>,
    /// The new status (never ON_LEAVE, which the form refuses) and its reason.
    pub status: Option<(String, Option<String>)>,
    /// Make (`true`) or remove (`false`) a Lead.
    pub is_lead: Option<bool>,
}

/// Applies `edit` to `link`, the person's current row, locked with their
/// user row. `admin` widens the end-date rule. Every refusal rolls the
/// whole edit back (the caller drops the transaction).
///
/// # Errors
/// [`Error::Refused`] with Django's text, or a failed query.
pub async fn edit(
    tx: &mut Transaction<'_, MySql>,
    by: &By<'_>,
    mut link: Link,
    edit: &Edit,
    admin: bool,
) -> Result<Changed, Error> {
    let mut changed = Changed::default();
    let conn = &mut **tx;
    if let Some(end) = edit.end_date {
        change_end_date(conn, by, &mut link, end, admin).await?;
    }
    if let Some((status, reason)) = &edit.status {
        let today = by.today();
        if link.intern_status == ON_LEAVE {
            return refused("This intern is on approved leave; their status can't be changed until the leave ends.");
        }
        match link.tenure(today) {
            Tenure::Upcoming => {
                return refused(format!("This intern hasn't started yet (starts {}).", day(link.join_date)));
            }
            Tenure::Ended => {
                return refused(format!(
                    "This intern's tenure ended on {}. Extend the end date to make them ACTIVE again, or deactivate them.",
                    day(link.end_date)
                ));
            }
            Tenure::Active => {}
        }
        if status != INACTIVE && rows::held(conn, &link.user_id).await?.is_empty() {
            rows::grant(conn, by, &link.user_id, &[role::INTERN], &mut changed).await?;
        }
        change_status(conn, by, &mut link, status, reason.as_deref()).await?;
    }
    save(conn, by, &link).await?;
    match edit.is_lead {
        Some(true) => changed.merge(promote(tx, by, &link.user_id).await?),
        Some(false) => changed.merge(remove_lead(tx, by, &link.user_id).await?),
        None => {}
    }
    Ok(changed)
}

/// `change_end_date`: Admins set any date from today on, and extending an
/// intern whose tenure ended (not one marked INACTIVE by hand) makes them
/// ACTIVE again. A Lead only moves a working intern's end later. Records
/// END_DATE_CHANGED.
async fn change_end_date(
    conn: &mut MySqlConnection,
    by: &By<'_>,
    link: &mut Link,
    new_end: NaiveDate,
    admin: bool,
) -> Result<(), Error> {
    let today = by.today();
    if new_end < today {
        return refused("end_date can't be in the past.");
    }
    if new_end < link.join_date {
        return refused("end_date can't be before join_date.");
    }
    let state = link.tenure(today);
    let reactivate = state == Tenure::Ended && !member::inactive_by_choice(conn, link, today).await?;
    if !admin {
        if state != Tenure::Active || link.intern_status == INACTIVE {
            return refused("Leads can only extend interns who are working now.");
        }
        if new_end <= link.end_date {
            return refused("Leads can only move the end date later.");
        }
    }
    let (old_end, old_status) = (link.end_date, link.intern_status.clone());
    link.end_date = new_end;
    if reactivate {
        ACTIVE.clone_into(&mut link.intern_status);
        link.previous_intern_status = None;
        link.status_reason = Some(format!("Tenure extended to {}", day(new_end)));
    }
    sqlx::query("UPDATE user_intern_team_link SET end_date = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(new_end)
        .bind(by.actor)
        .bind(by.now)
        .bind(&link.id)
        .execute(&mut *conn)
        .await?;
    let old = json!({"end_date": old_end.to_string(), "status": old_status});
    let new = json!({"end_date": new_end.to_string(), "status": link.intern_status});
    let entry = Entry { action: "END_DATE_CHANGED", old: Some(old), new: Some(new), reason: None };
    rows::history(conn, by, link, entry).await?;
    Ok(())
}

/// `change_status`: the new status and its reason (leaving ON_LEAVE drops
/// the status to restore). Records STATUS_CHANGED when the status differs.
async fn change_status(
    conn: &mut MySqlConnection,
    by: &By<'_>,
    link: &mut Link,
    status: &str,
    reason: Option<&str>,
) -> sqlx::Result<()> {
    let old = std::mem::replace(&mut link.intern_status, status.to_owned());
    if old == ON_LEAVE && status != ON_LEAVE {
        link.previous_intern_status = None;
    }
    link.status_reason = reason.map(str::to_owned);
    if old != status {
        let entry = Entry {
            action: "STATUS_CHANGED",
            old: Some(json!({"status": old})),
            new: Some(json!({"status": status})),
            reason,
        };
        rows::history(conn, by, link, entry).await?;
    }
    Ok(())
}

/// The row's status columns as `link` has them, and who changed it when.
async fn save(conn: &mut MySqlConnection, by: &By<'_>, link: &Link) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE user_intern_team_link SET intern_status = ?, previous_intern_status = ?, status_reason = ?, \
         updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&link.intern_status)
    .bind(&link.previous_intern_status)
    .bind(&link.status_reason)
    .bind(by.actor)
    .bind(by.now)
    .bind(&link.id)
    .execute(conn)
    .await
    .map(drop)
}
