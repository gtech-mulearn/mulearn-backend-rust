//! The mentor jobs: Django's `mu_celery/mentor_tasks.py`, which no worker
//! ever imported, so none of them ever ran (W5-CEL-5).
//!
//! | Job | UTC | Does |
//! |---|---|---|
//! | [`Sessions`] | every 15 min | a scheduled session past its end becomes COMPLETED |
//! | [`Applications`] | 00:20 | a pending application past its nomination expiry is rejected |
//! | [`Grants`] | 00:25 | a grant past its expiry revokes its application |
//!
//! Each status change and its note are written in one transaction; Django
//! saved the change, then wrote the note and swallowed its failure
//! (W5-CEL-19). Rows are read without locks, then locked by id and checked
//! again, as Django's session command did.

use std::time::Duration;

use chrono::NaiveDateTime;
use mentors::model::{PENDING, REJECTED};
use mentors::review::grants::EXPIRED_NOTE;
use mentors::sessions::SCHEDULED;
use mentors::sessions::edit::complete_sessions;
use notify::write::Note;
use platform::db::LOCK_CHUNK;
use platform::sql::{Arg, execute, fetch_in};

use super::sweep::{Run, Sweep, recent};
use crate::registry::JobError;

/// `transition_mentorship_session_statuses`: every SCHEDULED session whose
/// `ends_at` has passed becomes COMPLETED and its MENTOR rows ATTENDED with
/// the session's minutes, through the mentor crate's completion. The
/// session keeps its `updated_by`, as Django's command saved only `status`
/// and `updated_at`.
#[derive(Default)]
pub struct Sessions;

impl Sweep for Sessions {
    const NAME: &'static str = "mu_celery.mentor_tasks.transition_mentorship_session_statuses";
    const DEADLINE: Duration = Duration::from_secs(600);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let due: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM mentorship_session WHERE status = ? AND ends_at <= ? AND is_deleted = 0 ORDER BY id",
        )
        .bind(SCHEDULED)
        .bind(run.now)
        .fetch_all(&mut *run.tx)
        .await?;
        for chunk in due.chunks(LOCK_CHUNK) {
            let locked: Vec<(String, NaiveDateTime, NaiveDateTime)> = fetch_in(
                &mut *run.tx,
                "SELECT id, starts_at, ends_at FROM mentorship_session WHERE status = ? AND ends_at <= ? \
                 AND is_deleted = 0 AND id IN ({ids}) ORDER BY id FOR UPDATE",
                &[Arg::Str(SCHEDULED.to_owned()), Arg::Time(run.now)],
                chunk,
            )
            .await?;
            let sessions: Vec<(&str, (NaiveDateTime, NaiveDateTime))> =
                locked.iter().map(|(id, starts, ends)| (id.as_str(), (*starts, *ends))).collect();
            complete_sessions(&mut run.tx, &sessions, None, run.now).await?;
            run.counts.add("completed", sessions.len());
        }
        Ok(())
    }
}

/// Django's note on an application its nomination outlived.
pub const APPLICATION_NOTE: &str = "Auto-rejected: nomination expired without action.";

/// `expire_stale_applications`: a PENDING application whose
/// `nomination_expires_at` has passed becomes REJECTED with Django's note,
/// by the system user (`updated_at` untouched, as Django), and the
/// applicant is told when the expiry is recent.
#[derive(Default)]
pub struct Applications;

impl Sweep for Applications {
    const NAME: &'static str = "mu_celery.mentor_tasks.expire_stale_applications";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let due: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM mentor_application WHERE status = ? AND nomination_expires_at < ? ORDER BY id",
        )
        .bind(PENDING)
        .bind(run.now)
        .fetch_all(&mut *run.tx)
        .await?;
        if due.is_empty() {
            return Ok(());
        }
        let system = run.system_user().await?;
        let mut expired: Vec<(String, String, String, NaiveDateTime)> = Vec::new();
        for chunk in due.chunks(LOCK_CHUNK) {
            expired.extend(
                fetch_in::<(String, String, String, NaiveDateTime), _>(
                    &mut *run.tx,
                    "SELECT id, user_id, mentor_tier, nomination_expires_at FROM mentor_application \
                     WHERE status = ? AND nomination_expires_at < ? AND id IN ({ids}) ORDER BY id FOR UPDATE",
                    &[Arg::Str(PENDING.to_owned()), Arg::Time(run.now)],
                    chunk,
                )
                .await?,
            );
        }
        for chunk in expired.chunks(LOCK_CHUNK) {
            let mut args =
                vec![Arg::Str(REJECTED.to_owned()), Arg::Str(APPLICATION_NOTE.to_owned()), Arg::Str(system.clone())];
            args.extend(chunk.iter().map(|(id, ..)| Arg::Str(id.clone())));
            let sql = format!(
                "UPDATE mentor_application SET status = ?, verification_note = ?, updated_by_id = ? WHERE id IN ({})",
                platform::sql::marks(chunk.len())
            );
            execute(&mut run.tx, sql, args).await?;
        }
        run.counts.add("expired", expired.len());
        let texts: Vec<(&str, String)> = expired
            .iter()
            .filter(|(.., at)| recent(*at, run.now))
            .map(|(_, user, tier, _)| {
                let text = format!(
                    "Your {tier} mentor application expired without a decision and has been automatically \
                     closed. You may re-apply."
                );
                (user.as_str(), text)
            })
            .collect();
        notify_each(run, "Mentor Application Expired", &texts, &system, expired.len()).await
    }
}

/// `expire_stale_grants`: a grant whose `expires_at` has passed revokes
/// its whole application, as the grant revoke route does (W4-MEN-25:
/// Django only deactivated the grant, leaving the role, the persona and
/// the application behind), by the system user; the mentor is told once
/// per expired grant when the expiry is recent. No code sets `expires_at`
/// yet, so the job finds nothing until one does.
#[derive(Default)]
pub struct Grants;

impl Sweep for Grants {
    const NAME: &'static str = "mu_celery.mentor_tasks.expire_stale_grants";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let due: Vec<(String, String, String, NaiveDateTime)> = sqlx::query_as(
            "SELECT g.application_id, a.user_id, g.scope_type, g.expires_at FROM mentor_scope_grant g \
             JOIN mentor_application a ON a.id = g.application_id \
             WHERE g.is_active = 1 AND g.expires_at < ? ORDER BY g.application_id, g.id",
        )
        .bind(run.now)
        .fetch_all(&mut *run.tx)
        .await?;
        if due.is_empty() {
            return Ok(());
        }
        let system = run.system_user().await?;
        let mut apps: Vec<String> = due.iter().map(|(app, ..)| app.clone()).collect();
        apps.dedup();
        // The application first, as the revoke route locks it, then the
        // grants checked again under that lock.
        let mut still: Vec<String> = Vec::new();
        for chunk in apps.chunks(LOCK_CHUNK) {
            fetch_in::<(String,), _>(
                &mut *run.tx,
                "SELECT id FROM mentor_application WHERE id IN ({ids}) ORDER BY id FOR UPDATE",
                &[],
                chunk,
            )
            .await?;
            let rows: Vec<(String,)> = fetch_in(
                &mut *run.tx,
                "SELECT DISTINCT application_id FROM mentor_scope_grant WHERE is_active = 1 AND expires_at < ? \
                 AND application_id IN ({ids})",
                &[Arg::Time(run.now)],
                chunk,
            )
            .await?;
            still.extend(rows.into_iter().map(|(id,)| id));
        }
        let changed = mentors::revoke::revoke_all(&mut run.tx, &still, &system, Some(EXPIRED_NOTE)).await?;
        let revoked: Vec<String> = changed.users().map(str::to_owned).collect();
        run.counts.add("revoked", still.len());
        run.changed.merge(changed);
        let texts: Vec<(&str, String)> = due
            .iter()
            .filter(|(app, user, _, at)| still.contains(app) && revoked.contains(user) && recent(*at, run.now))
            .map(|(_, user, scope, _)| {
                let text = format!(
                    "Your {scope} mentor authority has expired and been revoked. Contact an admin if this needs renewal."
                );
                (user.as_str(), text)
            })
            .collect();
        let expired = due.iter().filter(|(app, ..)| still.contains(app)).count();
        notify_each(run, "Mentor Scope Grant Expired", &texts, &system, expired).await
    }
}

/// Writes one plain note titled `title` per `(user, text)` pair, by
/// `system`, and counts them; `rows` is how many rows changed, the rest of
/// which count as `quiet` (W5-CEL-5).
///
/// # Errors
/// A failed write.
pub async fn notify_each(
    run: &mut Run,
    title: &str,
    texts: &[(&str, String)],
    system: &str,
    rows: usize,
) -> Result<(), JobError> {
    let notes: Vec<(&str, Note<'_>)> = texts
        .iter()
        .map(|(user, text)| (*user, Note { title, description: text, button: None, url: None, created_by: system }))
        .collect();
    let written = run.out.personal_each(&mut run.tx, &notes).await?;
    run.counts.add("notified", written);
    run.counts.add("quiet", rows.saturating_sub(texts.len()));
    Ok(())
}
