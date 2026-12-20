//! The mentors a group write appoints (owner ruling Q2).
//!
//! A new mentor must hold an approved mentor application, and their mentor
//! profile, if any, must be active. Each gets an active mentor link to the
//! group and an active `IG_MENTOR` grant tied to that application, and a
//! notification. Django gave any user the global "Mentor" role (W2-IGA-42),
//! and on dev could not create the grant (its application is required
//! there, W2-IGA-52). A mentor the group already has stays when the list is
//! sent again, approved or not: groups keep the mentors Django appointed,
//! and the dashboard sends the whole list on every save (W2-IGA-57).
//! Mentors left out of the list lose the link and the grant (W2-IGA-7).
//!
//! Everything runs in the write's transaction, in a fixed number of
//! statements whatever the number of mentors; the returned users' cached
//! roles are dropped after the commit.

use std::collections::{HashMap, HashSet};

use notify::write::Outbox;
use platform::search::fold;
use platform::sql::{Arg, fetch_in, query_in};
use platform::time::now_micros;
use platform::{bind_args, py};
use serde_json::Value;
use sqlx::{MySqlConnection, MySqlPool};

use super::fields::Bad;
use super::staff::{Actor, Target, mentor_note, notify, page};

/// A listed mentor.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Candidate {
    /// User id.
    pub user_id: String,
    /// μID as stored.
    pub muid: String,
    /// Their mentor profile, if any.
    pub profile: Option<String>,
    /// Their latest approved mentor application, if any.
    pub application: Option<String>,
    /// Whether their profile is active (`None` without a profile).
    pub profile_active: Option<bool>,
    /// Already an active mentor of the group.
    pub kept: bool,
}

impl Candidate {
    /// May be appointed: an approved application and no inactive profile.
    ///
    /// ```
    /// use groups::write::mentors::Candidate;
    /// let c = |application: Option<&str>, profile_active| Candidate {
    ///     user_id: "u".into(), muid: "m".into(), profile: None,
    ///     application: application.map(Into::into), profile_active, kept: false,
    /// };
    /// assert!(c(Some("a"), None).approved() && c(Some("a"), Some(true)).approved());
    /// assert!(!c(Some("a"), Some(false)).approved() && !c(None, Some(true)).approved());
    /// ```
    pub fn approved(&self) -> bool {
        self.application.is_some() && self.profile_active != Some(false)
    }
}

/// Checks every μID in `muids`: an approved mentor, or one group `ig`
/// already has.
///
/// # Errors
/// [`Bad::Text`] naming the others, or a failed query.
pub async fn approved_mentors(pool: &MySqlPool, ig: Option<&str>, muids: &[String]) -> Result<Vec<Candidate>, Bad> {
    if muids.is_empty() {
        return Ok(Vec::new());
    }
    let found: Vec<Candidate> = fetch_in(
        pool,
        "SELECT u.id AS user_id, u.muid,
                (SELECT m.id FROM user_mentor m WHERE m.user_id = u.id ORDER BY m.created_at, m.id LIMIT 1) AS profile,
                (SELECT a.id FROM mentor_application a WHERE a.user_id = u.id AND a.status = 'APPROVED'
                  ORDER BY a.created_at DESC, a.id DESC LIMIT 1) AS application,
                (SELECT m.is_active = 1 FROM user_mentor m WHERE m.user_id = u.id
                  ORDER BY m.created_at, m.id LIMIT 1) AS profile_active,
                EXISTS (SELECT 1 FROM user_ig_link l WHERE l.user_id = u.id AND l.ig_id = ?
                         AND l.assignment_type = 'MENTOR' AND l.is_active = 1) AS kept
         FROM `user` u WHERE u.muid IN ({ids}) AND u.suspended_at IS NULL AND u.suspended_by IS NULL",
        &[Arg::Str(ig.unwrap_or_default().to_owned())],
        muids,
    )
    .await
    .map_err(Bad::Db)?;
    let ok: HashMap<String, &Candidate> =
        found.iter().filter(|c| c.kept || c.approved()).map(|c| (fold(&c.muid), c)).collect();
    let refused: Vec<Value> =
        muids.iter().filter(|m| !ok.contains_key(&fold(m))).map(|m| Value::from(m.as_str())).collect();
    if !refused.is_empty() {
        return Err(Bad::Text(format!("Not approved mentors in 'mentors': {}", py::repr(&Value::Array(refused)))));
    }
    Ok(muids.iter().filter_map(|m| ok.get(&fold(m)).map(|c| (*c).clone())).collect())
}

/// Runs `sql` with `args` bound in order.
async fn run(conn: &mut MySqlConnection, sql: String, args: Vec<Arg>) -> sqlx::Result<()> {
    bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), args).execute(conn).await.map(|_| ())
}

/// `n` copies of a `VALUES` row.
fn rows_of(row: &str, n: usize) -> String {
    vec![row; n].join(", ")
}

/// Makes `mentors` (from [`approved_mentors`]) the group's mentors.
/// Returns the users whose standing changed.
///
/// # Errors
/// A failed query.
pub async fn sync_mentors(
    conn: &mut MySqlConnection,
    outbox: &mut Outbox,
    ig: &Target<'_>,
    mentors: &[Candidate],
    actor: &Actor<'_>,
) -> sqlx::Result<Vec<String>> {
    let now = now_micros();
    let links: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT id, user_id, is_active = 1 FROM user_ig_link
         WHERE ig_id = ? AND assignment_type = 'MENTOR' ORDER BY created_at, id FOR UPDATE",
    )
    .bind(ig.id)
    .fetch_all(&mut *conn)
    .await?;
    let wanted: HashSet<&str> = mentors.iter().map(|c| c.user_id.as_str()).collect();
    let dropped: Vec<&str> = links
        .iter()
        .filter(|(_, u, active)| *active && !wanted.contains(u.as_str()))
        .map(|(_, u, _)| u.as_str())
        .collect();
    if !dropped.is_empty() {
        let at = [Arg::Time(now), Arg::Str(ig.id.to_owned())];
        query_in(
            "UPDATE user_ig_link SET is_active = 0, unassigned_at = ?
             WHERE ig_id = ? AND assignment_type = 'MENTOR' AND is_active = 1 AND user_id IN ({ids})",
            &at,
            &dropped,
        )
        .execute(&mut *conn)
        .await?;
        let revoke = [Arg::Str(actor.id.to_owned()), Arg::Time(now), Arg::Str(ig.id.to_owned())];
        query_in(
            "UPDATE mentor_scope_grant g JOIN user_mentor m ON m.id = g.mentor_id
             SET g.is_active = 0, g.revoked_by = ?, g.revoked_at = ?
             WHERE g.scope_type = 'IG_MENTOR' AND g.scope_id = ? AND g.is_active = 1 AND m.user_id IN ({ids})",
            &revoke,
            &dropped,
        )
        .execute(&mut *conn)
        .await?;
    }
    let approved: Vec<&Candidate> = mentors.iter().filter(|c| c.approved()).collect();
    grant(conn, &approved, ig.id, actor.id).await?;
    let by_user: HashMap<&str, &(String, String, bool)> = links.iter().map(|l| (l.1.as_str(), l)).collect();
    let lapsed: Vec<&str> = mentors
        .iter()
        .filter_map(|c| by_user.get(c.user_id.as_str()))
        .filter(|(_, _, active)| !active)
        .map(|(id, ..)| id.as_str())
        .collect();
    if !lapsed.is_empty() {
        query_in(
            "UPDATE user_ig_link SET is_active = 1, assigned_by = ?, unassigned_at = NULL WHERE id IN ({ids})",
            &[Arg::Str(actor.id.to_owned())],
            &lapsed,
        )
        .execute(&mut *conn)
        .await?;
    }
    let new: Vec<&str> = mentors.iter().map(|c| c.user_id.as_str()).filter(|u| !by_user.contains_key(u)).collect();
    if !new.is_empty() {
        let mut args = Vec::with_capacity(new.len() * 6);
        for user in &new {
            let id = uuid::Uuid::new_v4().to_string();
            args.extend([id, (*user).to_owned(), ig.id.to_owned(), actor.id.to_owned()].map(Arg::Str));
            args.extend([Arg::Time(now), Arg::Str(actor.id.to_owned())]);
        }
        let sql = format!(
            "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active,
                                       assigned_by) VALUES {}",
            rows_of("(?, ?, ?, ?, ?, 'MENTOR', 1, ?)", new.len())
        );
        run(conn, sql, args).await?;
    }
    let added: Vec<&str> = mentors
        .iter()
        .map(|c| c.user_id.as_str())
        .filter(|u| by_user.get(u).is_none_or(|(_, _, active)| !active))
        .collect();
    notify(conn, outbox, &added, mentor_note(ig, actor), &page(ig), actor).await?;
    Ok(dropped.iter().chain(&added).map(|u| (*u).to_owned()).collect())
}

/// Active `IG_MENTOR` grants on the group for `approved`, tied to their
/// applications, after a mentor profile (Django's `UserMentor` defaults)
/// for those without one: two statements.
async fn grant(conn: &mut MySqlConnection, approved: &[&Candidate], ig: &str, actor: &str) -> sqlx::Result<()> {
    if approved.is_empty() {
        return Ok(());
    }
    let now = now_micros();
    let mut profiles: Vec<(String, &str)> = Vec::with_capacity(approved.len());
    let mut fresh = Vec::new();
    for c in approved {
        let application = c.application.as_deref().unwrap_or_default();
        if let Some(id) = &c.profile {
            profiles.push((id.clone(), application));
        } else {
            let id = uuid::Uuid::new_v4().to_string();
            fresh.extend([Arg::Str(id.clone()), Arg::Str(c.user_id.clone()), Arg::Str(actor.to_owned())]);
            fresh.extend([Arg::Time(now), Arg::Str(actor.to_owned()), Arg::Time(now)]);
            profiles.push((id, application));
        }
    }
    if !fresh.is_empty() {
        let sql = format!(
            "INSERT INTO user_mentor (id, user_id, updated_by, updated_at, created_by, created_at, is_active) VALUES {}",
            rows_of("(?, ?, ?, ?, ?, ?, 1)", fresh.len() / 6)
        );
        run(conn, sql, fresh).await?;
    }
    let mut args = Vec::with_capacity(profiles.len() * 6);
    for (profile, application) in &profiles {
        args.extend([uuid::Uuid::new_v4().to_string(), profile.clone(), ig.to_owned(), actor.to_owned()].map(Arg::Str));
        args.extend([Arg::Time(now), Arg::Str((*application).to_owned())]);
    }
    let sql = format!(
        "INSERT INTO mentor_scope_grant (id, mentor_id, scope_type, scope_id, is_active, granted_by, granted_at,
                                         application_id)
         VALUES {}
         ON DUPLICATE KEY UPDATE
           granted_by = IF(is_active = 1, granted_by, VALUES(granted_by)),
           granted_at = IF(is_active = 1, granted_at, VALUES(granted_at)),
           application_id = IF(is_active = 1, application_id, VALUES(application_id)),
           revoked_by = IF(is_active = 1, revoked_by, NULL),
           revoked_at = IF(is_active = 1, revoked_at, NULL),
           is_active = 1",
        rows_of("(?, ?, 'IG_MENTOR', ?, 1, ?, ?, ?)", profiles.len())
    );
    run(conn, sql, args).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_rows_repeat() {
        assert_eq!(rows_of("(?, 1)", 3), "(?, 1), (?, 1), (?, 1)");
        assert_eq!(rows_of("(?)", 1), "(?)");
    }
}
