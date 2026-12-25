//! Deactivating a team (Django `InternTeamAPI.delete`): refused while it
//! has members; leftover current rows of people without an intern role are
//! ended, each with a DEACTIVATED history row (W4-INT-21: Django wrote
//! none).

use platform::sql::{Arg, query_in};
use serde_json::json;
use sqlx::{MySql, Transaction};

use super::rows::{self, Record};
use super::{By, Error, refused};
use crate::member::{HOLDS_MEMBER_ROLE, LINK_COLUMNS, Link};
use crate::model::INACTIVE;

/// `EXIT_REASON_TEAM_DEACTIVATED`.
pub const EXIT_REASON_TEAM_DEACTIVATED: &str = "Team deactivated";

/// What deactivating a team did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// Nothing: the team still has this many members.
    Members(i64),
    /// Deactivated, after ending this many leftover rows.
    Done(u64),
}

/// A [`Link`] and whether its person holds a member role.
#[derive(Debug, sqlx::FromRow)]
struct Current {
    #[sqlx(flatten)]
    link: Link,
    member: bool,
}

/// Deactivates team `team_id`, its row and current rows locked first.
///
/// # Errors
/// [`Error::Refused`] for an unknown or inactive team, or a failed query.
pub async fn close_team(tx: &mut Transaction<'_, MySql>, by: &By<'_>, team_id: &str) -> Result<Closed, Error> {
    let conn = &mut **tx;
    let active: Option<bool> = sqlx::query_scalar("SELECT is_active FROM intern_teams WHERE id = ? FOR UPDATE")
        .bind(team_id)
        .fetch_optional(&mut *conn)
        .await?;
    match active {
        None => return refused("Team not found."),
        Some(false) => return refused("Team is already inactive."),
        Some(true) => {}
    }
    sqlx::query("SELECT id FROM user_intern_team_link WHERE team_id = ? AND is_current = 1 ORDER BY id FOR UPDATE")
        .bind(team_id)
        .fetch_all(&mut *conn)
        .await?;
    let sql = format!(
        "SELECT {LINK_COLUMNS}, ({HOLDS_MEMBER_ROLE}) AS member FROM user_intern_team_link m \
         WHERE m.team_id = ? AND m.is_current = 1 ORDER BY m.id"
    );
    let current: Vec<Current> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(team_id).fetch_all(&mut *conn).await?;
    let members = current.iter().filter(|c| c.member).count();
    if members > 0 {
        return Ok(Closed::Members(i64::try_from(members).unwrap_or(i64::MAX)));
    }
    let ids: Vec<&str> = current.iter().map(|c| c.link.id.as_str()).collect();
    if !ids.is_empty() {
        let sql = "UPDATE user_intern_team_link SET intern_status = ?, is_current = 0, exit_reason = ?, \
                   end_date = LEAST(end_date, ?), updated_by = ?, updated_at = ? WHERE id IN ({ids})";
        let before = [
            Arg::Str(INACTIVE.into()),
            Arg::Str(EXIT_REASON_TEAM_DEACTIVATED.into()),
            Arg::Date(by.today()),
            Arg::Str(by.actor.into()),
            Arg::Time(by.now),
        ];
        query_in(sql, &before, &ids).execute(&mut *conn).await?;
        let records: Vec<Record<'_>> = current
            .iter()
            .map(|c| Record {
                action: "DEACTIVATED",
                link_id: &c.link.id,
                user_id: &c.link.user_id,
                team_id,
                from_team_id: None,
                old: Some(json!({"status": c.link.intern_status, "is_current": true})),
                new: Some(json!({"status": INACTIVE, "is_current": false})),
                reason: Some(EXIT_REASON_TEAM_DEACTIVATED),
            })
            .collect();
        rows::record_many(conn, by, &records).await?;
    }
    sqlx::query(
        "UPDATE intern_teams SET is_active = 0, deactivated_at = ?, deactivated_by = ?, updated_by = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(by.now)
    .bind(by.actor)
    .bind(by.actor)
    .bind(by.now)
    .bind(team_id)
    .execute(&mut *conn)
    .await?;
    Ok(Closed::Done(ids.len() as u64))
}
