//! One person through the bulk import or a role grant (Django
//! `import_intern`, `assign_member_role`): onboard someone who is not a
//! member, promote a member of the same team, refuse everything else. An
//! import never moves a person between teams, never adds a second
//! membership and never demotes a Lead.

use chrono::NaiveDate;
use platform::db::{NO_USER, lock_user};
use platform::permission::role;
use sqlx::{MySql, MySqlConnection, Transaction};

use super::rows;
use super::{By, Changed, Error, Tenure, onboard, promote, refused, validate_tenure};
use crate::member::{self, HOLDS_MEMBER_ROLE, Tenure as State};
use crate::model::INACTIVE;

/// What happened to the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Put into the team.
    Onboarded,
    /// Made a Lead of the team they were in.
    Promoted,
}

/// `import_intern`: `user_id` into `team_id` (as a Lead with `make_lead`).
/// A new intern needs both dates.
///
/// # Errors
/// [`Error::Refused`] with Django's text, or a failed query.
pub async fn import(
    tx: &mut Transaction<'_, MySql>,
    by: &By<'_>,
    user_id: &str,
    team_id: &str,
    make_lead: bool,
    (join, end): (Option<NaiveDate>, Option<NaiveDate>),
) -> Result<(Outcome, Changed), Error> {
    let today = by.today();
    if !lock_user(tx, user_id).await?.is_active() {
        return refused(NO_USER);
    }
    let conn = &mut **tx;
    let link = member::current_locked(conn, user_id).await?;
    let held = rows::held(conn, user_id).await?;
    let Some(link) = link.filter(|_| !held.is_empty()) else {
        let tenure = validate_tenure(join, end, today).map_err(Error::Refused)?;
        let (_, changed) = onboard(tx, by, user_id, team_id, tenure, make_lead).await?;
        return Ok((Outcome::Onboarded, changed));
    };
    if link.intern_status == INACTIVE || link.tenure(today) != State::Active {
        // Onboarding refuses them with the "ended" or "not started" text.
        let tenure = Tenure { join_date: join.unwrap_or(today), end_date: end.unwrap_or(today) };
        let (_, changed) = onboard(tx, by, user_id, team_id, tenure, make_lead).await?;
        return Ok((Outcome::Onboarded, changed));
    }
    let team = rows::team_name(conn, &link.team_id).await?;
    if link.team_id != team_id {
        return refused(format!(
            "This user is already an active intern in {team}. Use interns/reassign/ to move them."
        ));
    }
    if !make_lead {
        return refused(format!("This user is already an active intern in {team}."));
    }
    if held.contains(&role::INTERN_LEAD) {
        return refused(format!("This user is already a Lead of {team}."));
    }
    Ok((Outcome::Promoted, promote(tx, by, user_id).await?))
}

/// The team of the person's current row while they are an active intern
/// (`active_membership`: not INACTIVE, a member role held).
async fn active_team(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<String>> {
    let sql = format!(
        "SELECT m.team_id FROM user_intern_team_link m WHERE m.user_id = ? AND m.is_current = 1 \
         AND m.intern_status <> 'INACTIVE' AND {HOLDS_MEMBER_ROLE} ORDER BY m.id LIMIT 1"
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(conn).await
}

/// `assign_member_role`: Intern or Intern Lead (`title`) through the role
/// routes, with [`import`]'s rules. Without `team_id` the person's own team
/// is used when they are an active intern (promoting needs no team);
/// otherwise `missing_team` is the refusal. Returns the team used.
///
/// # Errors
/// [`Error::Refused`] with Django's text, or a failed query.
pub async fn assign_member_role(
    tx: &mut Transaction<'_, MySql>,
    by: &By<'_>,
    (user_id, title): (&str, &str),
    team_id: Option<&str>,
    missing_team: &str,
    dates: (Option<NaiveDate>, Option<NaiveDate>),
) -> Result<(Outcome, String, Changed), Error> {
    let team = match team_id {
        Some(team) => team.to_owned(),
        None => match active_team(tx, user_id).await? {
            Some(team) => team,
            None => return refused(missing_team),
        },
    };
    let (outcome, changed) = import(tx, by, user_id, &team, title == role::INTERN_LEAD, dates).await?;
    Ok((outcome, team, changed))
}
