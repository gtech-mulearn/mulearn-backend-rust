//! Moving interns to another team (Django `ManageInternReassignAPI`,
//! `move_membership`), batched: the people are locked once in id order and
//! every write is one statement for the whole list (W4-INT-9).

use chrono::NaiveDate;
use platform::sql::{Arg, fetch_in, query_in, repeat_row};
use serde_json::json;
use sqlx::{MySql, Transaction};

use super::rows::{self, Record};
use super::{By, Error, refused};
use crate::member::{LINK_COLUMNS, Link, Tenure};
use crate::model::{INACTIVE, PENDING, day};

/// The people a reassign moved and skipped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moved {
    /// The current rows that moved (as they were), in user id order.
    pub moved: Vec<Link>,
    /// The people already in the team, in user id order.
    pub already: Vec<String>,
    /// The moved people holding Intern Lead, in user id order.
    pub leads: Vec<String>,
}

/// What a reassign did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reassigned {
    /// Nothing: these ids have no current row (unknown or deactivated).
    NotCurrent(Vec<String>),
    /// Done.
    Done(Moved),
}

/// The refusal for a person the move cannot take (`move_membership`).
fn movable(link: &Link, today: NaiveDate) -> Result<(), Error> {
    match link.tenure(today) {
        Tenure::Upcoming => refused(format!("This intern hasn't started yet (starts {}).", day(link.join_date))),
        Tenure::Ended => ended(link),
        Tenure::Active if link.intern_status == INACTIVE => ended(link),
        Tenure::Active => Ok(()),
    }
}

fn ended(link: &Link) -> Result<(), Error> {
    refused(format!("This intern's tenure ended on {}. Extend it or deactivate them first.", day(link.end_date)))
}

/// Moves the current rows of `user_ids` (deduplicated) into `team_id` from
/// today to `end_date`. Each old row ends today ("Reassigned to {team}"); the
/// new row keeps the status, the status to restore and its reason. PENDING
/// leave of the old team (or of none) moves too; roles stay, so a Lead now
/// leads the new team. Records REASSIGNED per person.
///
/// # Errors
/// [`Error::Refused`] with Django's text (the first person refused, in id
/// order), or a failed query.
pub async fn reassign(
    tx: &mut Transaction<'_, MySql>,
    by: &By<'_>,
    user_ids: &[String],
    team_id: &str,
    end_date: NaiveDate,
) -> Result<Reassigned, Error> {
    let mut ids: Vec<&str> = user_ids.iter().map(String::as_str).collect();
    ids.sort_unstable();
    ids.dedup();
    platform::db::lock_users(tx, &ids).await?;
    let lock = "SELECT id FROM user_intern_team_link WHERE user_id IN ({ids}) ORDER BY id FOR UPDATE";
    fetch_in::<(String,), _>(&mut **tx, lock, &[], &ids).await?;
    let sql = format!(
        "SELECT {LINK_COLUMNS} FROM user_intern_team_link m WHERE m.is_current = 1 AND m.user_id IN ({{ids}}) \
         ORDER BY m.user_id, m.id"
    );
    let mut current: Vec<Link> = fetch_in(&mut **tx, &sql, &[], &ids).await?;
    current.dedup_by(|a, b| a.user_id == b.user_id);
    let missing: Vec<String> =
        ids.iter().filter(|id| !current.iter().any(|l| l.user_id == **id)).map(|id| (*id).to_owned()).collect();
    if !missing.is_empty() {
        return Ok(Reassigned::NotCurrent(missing));
    }
    let conn = &mut **tx;
    rows::lock_active_team(conn, team_id).await?;
    let (already, to_move): (Vec<Link>, Vec<Link>) = current.into_iter().partition(|l| l.team_id == team_id);
    let mut done = Moved { already: already.into_iter().map(|l| l.user_id).collect(), ..Moved::default() };
    if to_move.is_empty() {
        return Ok(Reassigned::Done(done));
    }
    let today = by.today();
    for link in &to_move {
        movable(link, today)?;
        if end_date < today {
            return refused("end_date is required and can't be in the past.");
        }
    }
    let exit = format!("Reassigned to {}", rows::team_name(conn, team_id).await?);
    let old_ids: Vec<&str> = to_move.iter().map(|l| l.id.as_str()).collect();
    let end_sql = "UPDATE user_intern_team_link SET intern_status = ?, is_current = 0, exit_reason = ?, \
                   end_date = LEAST(end_date, ?), updated_by = ?, updated_at = ? WHERE id IN ({ids})";
    let before = [
        Arg::Str(INACTIVE.into()),
        Arg::Str(exit.clone()),
        Arg::Date(today),
        Arg::Str(by.actor.into()),
        Arg::Time(by.now),
    ];
    query_in(end_sql, &before, &old_ids).execute(&mut *conn).await?;
    let new_ids: Vec<String> = to_move.iter().map(|_| uuid::Uuid::new_v4().to_string()).collect();
    let insert = format!(
        "INSERT INTO user_intern_team_link (id, user_id, team_id, intern_status, previous_intern_status, status_reason, \
         exit_reason, is_current, join_date, end_date, created_by, created_at, updated_by, updated_at) VALUES {}",
        repeat_row("(?, ?, ?, ?, ?, ?, NULL, 1, ?, ?, ?, ?, ?, ?)", to_move.len())
    );
    let q = to_move.iter().zip(&new_ids).fold(sqlx::query(sqlx::AssertSqlSafe(insert)), |q, (l, id)| {
        q.bind(id)
            .bind(&l.user_id)
            .bind(team_id)
            .bind(&l.intern_status)
            .bind(&l.previous_intern_status)
            .bind(&l.status_reason)
            .bind(today)
            .bind(end_date)
            .bind(by.actor)
            .bind(by.now)
            .bind(by.actor)
            .bind(by.now)
    });
    q.execute(&mut *conn).await?;
    let records: Vec<Record<'_>> = to_move
        .iter()
        .zip(&new_ids)
        .map(|(l, id)| Record {
            action: "REASSIGNED",
            link_id: id,
            user_id: &l.user_id,
            team_id,
            from_team_id: Some(&l.team_id),
            old: Some(json!({"team_link_id": l.id, "status": l.intern_status, "end_date": l.end_date.to_string()})),
            new: Some(json!({"team_link_id": id, "status": l.intern_status, "join_date": today.to_string(),
                             "end_date": end_date.to_string()})),
            reason: Some(&exit),
        })
        .collect();
    rows::record_many(conn, by, &records).await?;
    move_pending_leave(conn, by, team_id, &to_move).await?;
    let lead_sql = concat!(
        "SELECT DISTINCT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE ",
        platform::held_link!("l"),
        " AND r.title COLLATE utf8mb4_bin = 'Intern Lead' AND l.user_id IN ({ids}) ORDER BY l.user_id"
    );
    let movers: Vec<&str> = to_move.iter().map(|l| l.user_id.as_str()).collect();
    let leads: Vec<(String,)> = fetch_in(&mut *conn, lead_sql, &[], &movers).await?;
    done.leads = leads.into_iter().map(|(id,)| id).collect();
    done.moved = to_move;
    Ok(Reassigned::Done(done))
}

/// PENDING leave of each mover in their old team (or in none) moves to `team_id`.
async fn move_pending_leave(
    conn: &mut sqlx::MySqlConnection,
    by: &By<'_>,
    team_id: &str,
    moved: &[Link],
) -> sqlx::Result<()> {
    let who = vec!["(user_id = ? AND (team_id = ? OR team_id IS NULL))"; moved.len()].join(" OR ");
    let sql = format!(
        "UPDATE intern_leave_request SET team_id = ?, updated_by = ?, updated_at = ? WHERE status = ? AND ({who})"
    );
    let q = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(team_id).bind(by.actor).bind(by.now).bind(PENDING);
    moved.iter().fold(q, |q, l| q.bind(&l.user_id).bind(&l.team_id)).execute(conn).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(join: u32, end: u32, status: &str) -> Link {
        let d = |n| NaiveDate::from_ymd_opt(2026, 3, n).unwrap();
        Link {
            id: "m".into(),
            user_id: "u".into(),
            team_id: "t".into(),
            intern_status: status.into(),
            previous_intern_status: None,
            status_reason: None,
            exit_reason: None,
            join_date: d(join),
            end_date: d(end),
        }
    }

    fn text(r: Result<(), Error>) -> String {
        match r {
            Err(Error::Refused(t)) => t,
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn only_working_interns_move() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 10).unwrap();
        assert!(movable(&link(1, 20, "ACTIVE"), today).is_ok());
        assert!(movable(&link(10, 10, "AT_RISK"), today).is_ok());
        assert_eq!(
            text(movable(&link(11, 20, "ACTIVE"), today)),
            "This intern hasn't started yet (starts 11 Mar 2026)."
        );
        let ended = "This intern's tenure ended on 09 Mar 2026. Extend it or deactivate them first.";
        assert_eq!(text(movable(&link(1, 9, "ACTIVE"), today)), ended);
        let inactive = "This intern's tenure ended on 20 Mar 2026. Extend it or deactivate them first.";
        assert_eq!(text(movable(&link(1, 20, "INACTIVE"), today)), inactive);
    }
}
