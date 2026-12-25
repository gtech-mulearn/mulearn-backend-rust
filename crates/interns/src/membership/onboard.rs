//! Onboarding (Django `validate_tenure`, `_overlapping_stint`,
//! `onboard_intern`).

use chrono::NaiveDate;
use platform::db::{NO_USER, lock_user};
use platform::permission::role;
use serde_json::json;
use sqlx::{MySql, MySqlConnection, Transaction};

use super::rows::{self, Entry};
use super::{By, Changed, EXIT_REASON_ROLE_REMOVED, Error, refused};
use crate::member::{self, Link, Tenure as State};
use crate::model::{ACTIVE, day};

/// A stint's first and last day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tenure {
    /// `join_date` (may be in the past).
    pub join_date: NaiveDate,
    /// `end_date` (not in the past, not before `join_date`).
    pub end_date: NaiveDate,
}

/// `validate_tenure`: both dates given, the end not before the start and
/// not before `today`.
///
/// ```
/// use interns::membership::validate_tenure;
/// let d = |n| chrono::NaiveDate::from_ymd_opt(2026, 3, n);
/// assert!(validate_tenure(d(1), d(9), d(5).unwrap()).is_ok());
/// assert_eq!(validate_tenure(None, d(9), d(5).unwrap()).unwrap_err(), "join_date and end_date are required (YYYY-MM-DD).");
/// assert_eq!(validate_tenure(d(9), d(8), d(5).unwrap()).unwrap_err(), "end_date can't be before join_date.");
/// assert_eq!(validate_tenure(d(1), d(4), d(5).unwrap()).unwrap_err(), "end_date can't be in the past.");
/// ```
///
/// # Errors
/// Django's text.
pub fn validate_tenure(join: Option<NaiveDate>, end: Option<NaiveDate>, today: NaiveDate) -> Result<Tenure, String> {
    let (Some(join_date), Some(end_date)) = (join, end) else {
        return Err("join_date and end_date are required (YYYY-MM-DD).".into());
    };
    if end_date < join_date {
        return Err("end_date can't be before join_date.".into());
    }
    if end_date < today {
        return Err("end_date can't be in the past.".into());
    }
    Ok(Tenure { join_date, end_date })
}

/// `_overlapping_stint`: `(team name, first day, last day)` of the latest
/// earlier stint overlapping `tenure`. A same-day handover is allowed, and
/// cancelled upcoming rows (join after end) are ignored. A leftover current
/// row counts up to today.
async fn overlap(
    conn: &mut MySqlConnection,
    user_id: &str,
    tenure: Tenure,
    leftover: Option<&Link>,
    today: NaiveDate,
) -> sqlx::Result<Option<(String, NaiveDate, NaiveDate)>> {
    let found: Option<(String, NaiveDate, NaiveDate)> = sqlx::query_as(
        "SELECT t.name, m.join_date, m.end_date FROM user_intern_team_link m JOIN intern_teams t ON t.id = m.team_id \
         WHERE m.user_id = ? AND m.join_date <= ? AND m.end_date > ? AND m.join_date <= m.end_date AND m.id <> ? \
         ORDER BY m.end_date DESC, m.join_date DESC, m.id LIMIT 1",
    )
    .bind(user_id)
    .bind(tenure.end_date)
    .bind(tenure.join_date)
    .bind(leftover.map_or("", |l| l.id.as_str()))
    .fetch_optional(&mut *conn)
    .await?;
    if found.is_some() {
        return Ok(found);
    }
    let Some(left) = leftover else { return Ok(None) };
    let effective_end = left.end_date.min(today);
    if left.join_date <= effective_end && left.join_date <= tenure.end_date && effective_end > tenure.join_date {
        return Ok(Some((rows::team_name(conn, &left.team_id).await?, left.join_date, effective_end)));
    }
    Ok(None)
}

/// `onboard_intern`: puts the user into `team_id` for `tenure`, as a Lead
/// too when `make_lead`. Refused for an inactive team, a person who is
/// already an intern (working, not started yet, or past their end date) and
/// dates overlapping an earlier stint. A leftover current row without a
/// member role is ended first. Records ONBOARDED (and LEAD_ADDED).
///
/// # Errors
/// [`Error::Refused`] with Django's text, or a failed query.
pub async fn onboard(
    tx: &mut Transaction<'_, MySql>,
    by: &By<'_>,
    user_id: &str,
    team_id: &str,
    tenure: Tenure,
    make_lead: bool,
) -> Result<(Link, Changed), Error> {
    let today = by.today();
    let tenure = validate_tenure(Some(tenure.join_date), Some(tenure.end_date), today).map_err(Error::Refused)?;
    if !lock_user(tx, user_id).await?.is_active() {
        return refused(NO_USER);
    }
    let conn = &mut **tx;
    let link = member::current_locked(conn, user_id).await?;
    rows::lock_active_team(conn, team_id).await?;
    let have = rows::held(conn, user_id).await?;
    if let Some(link) = link.as_ref().filter(|_| !have.is_empty()) {
        let name = rows::person_name(conn, user_id).await?;
        let team = rows::team_name(conn, &link.team_id).await?;
        return refused(match link.tenure(today) {
            State::Ended => format!(
                "{name}'s internship in {team} ended on {}. Extend it or deactivate them first.",
                day(link.end_date)
            ),
            State::Upcoming => format!("{name} is already added to {team}, starting on {}.", day(link.join_date)),
            State::Active => format!("This user is already an active intern in {team}."),
        });
    }
    if let Some((team, first, last)) = overlap(conn, user_id, tenure, link.as_ref(), today).await? {
        let name = rows::person_name(conn, user_id).await?;
        return refused(format!(
            "Dates overlap {name}'s previous stint in {team} ({} to {}). Use a join_date on or after {}.",
            day(first),
            day(last),
            day(last)
        ));
    }
    if let Some(left) = &link {
        rows::end(conn, by, left, left.exit_reason.as_deref().unwrap_or(EXIT_REASON_ROLE_REMOVED)).await?;
    }
    let new = rows::join(conn, by, user_id, team_id, (tenure.join_date, tenure.end_date)).await?;
    let mut changed = Changed::default();
    let titles: &[&'static str] = if make_lead { &[role::INTERN, role::INTERN_LEAD] } else { &[role::INTERN] };
    rows::grant(conn, by, user_id, titles, &mut changed).await?;
    let onboarded =
        json!({"status": ACTIVE, "join_date": tenure.join_date.to_string(), "end_date": tenure.end_date.to_string()});
    rows::history(conn, by, &new, Entry { action: "ONBOARDED", old: None, new: Some(onboarded), reason: None }).await?;
    if make_lead && !have.contains(&role::INTERN_LEAD) {
        let (old, lead) = (json!({"is_lead": false}), json!({"is_lead": true}));
        rows::history(conn, by, &new, Entry { action: "LEAD_ADDED", old: Some(old), new: Some(lead), reason: None })
            .await?;
    }
    Ok((new, changed))
}
