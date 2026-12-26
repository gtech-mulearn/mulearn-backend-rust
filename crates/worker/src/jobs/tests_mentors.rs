//! The mentor and company jobs on their own rows, each in a dry run: the
//! rule, then a second run that changes nothing.

use chrono::{NaiveDateTime, TimeDelta};
use sqlx::MySqlConnection;

use super::companies::StaleJobs;
use super::fixtures::{db, hold, id, notes, number, text, user, with_system};
use super::mentors::{APPLICATION_NOTE, Applications, Grants, Sessions};
use super::sweep::{Counts, Sweep};

async fn session(c: &mut MySqlConnection, by: &str, status: &str, ends: NaiveDateTime, deleted: bool) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO mentorship_session (id, title, starts_at, ends_at, status, is_deleted, created_by, created_at, \
         updated_by, updated_at) VALUES (?, 'WJX', ?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(ends - TimeDelta::minutes(90))
    .bind(ends)
    .bind(status)
    .bind(deleted)
    .bind(by)
    .bind(by)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

async fn attend(c: &mut MySqlConnection, session: &str, user: &str, role: &str) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO mentorship_session_user_link (id, session_id, user_id, participant_role, created_at) \
         VALUES (?, ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(session)
    .bind(user)
    .bind(role)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn a_scheduled_session_that_ended_is_completed_with_its_mentor_minutes() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let now = run.now;
    let c = &mut *run.tx;
    let mentor = user(c, "WJX Mentor").await;
    let mentee = user(c, "WJX Mentee").await;
    let ended = session(c, &mentor, "SCHEDULED", now - TimeDelta::minutes(5), false).await;
    let mentor_link = attend(c, &ended, &mentor, "MENTOR").await;
    let mentee_link = attend(c, &ended, &mentee, "MENTEE").await;
    let later = session(c, &mentor, "SCHEDULED", now + TimeDelta::minutes(30), false).await;
    let deleted = session(c, &mentor, "SCHEDULED", now - TimeDelta::minutes(5), true).await;
    let requested = session(c, &mentor, "REQUESTED", now - TimeDelta::minutes(5), false).await;

    Sessions.work(&mut run).await.unwrap();
    assert!(run.counts.get("completed") >= 1);
    let c = &mut *run.tx;
    let status = "SELECT status FROM mentorship_session WHERE id = ?";
    assert_eq!(text(c, status, &ended).await.as_deref(), Some("COMPLETED"));
    let by = text(c, "SELECT updated_by FROM mentorship_session WHERE id = ?", &ended).await;
    assert_eq!(by.as_deref(), Some(mentor.as_str()), "the session keeps its updated_by");
    for (id, kept) in [(&later, "SCHEDULED"), (&deleted, "SCHEDULED"), (&requested, "REQUESTED")] {
        assert_eq!(text(c, status, id).await.as_deref(), Some(kept));
    }
    let link: (String, Option<i32>) =
        sqlx::query_as("SELECT attendance_status, contributed_minutes FROM mentorship_session_user_link WHERE id = ?")
            .bind(&mentor_link)
            .fetch_one(&mut *c)
            .await
            .unwrap();
    assert_eq!(link, ("ATTENDED".to_owned(), Some(90)));
    let mentee_status = "SELECT attendance_status FROM mentorship_session_user_link WHERE id = ?";
    assert_eq!(text(c, mentee_status, &mentee_link).await.as_deref(), Some("INVITED"));

    run.counts = Counts::default();
    Sessions.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("completed"), 0);
    run.finish().await.unwrap();
}

async fn application(c: &mut MySqlConnection, user: &str, status: &str, expires: Option<NaiveDateTime>) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO mentor_application (id, user_id, mentor_tier, status, nomination_expires_at, created_by_id, \
         updated_by_id, created_at, updated_at) VALUES (?, ?, 'IG_MENTOR', ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(user)
    .bind(status)
    .bind(expires)
    .bind(user)
    .bind(user)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn a_pending_nomination_that_expired_is_rejected_and_only_a_fresh_one_is_told() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let now = run.now;
    let c = &mut *run.tx;
    let system = user(c, "WJX System").await;
    let fresh = user(c, "WJX Fresh").await;
    let fresh_app = application(c, &fresh, "PENDING", Some(now - TimeDelta::hours(2))).await;
    let old = user(c, "WJX Old").await;
    let old_app = application(c, &old, "PENDING", Some(now - TimeDelta::days(5))).await;
    let open = user(c, "WJX Open").await;
    let open_app = application(c, &open, "PENDING", Some(now + TimeDelta::days(1))).await;
    let approved_app = application(c, &open, "APPROVED", Some(now - TimeDelta::hours(2))).await;

    let refused = Applications.work(&mut run).await.unwrap_err().to_string();
    assert!(refused.contains("SYSTEM_ADMIN_ID is not set"), "{refused}");
    run.core = with_system(&t.env.core, Some(&system));
    Applications.work(&mut run).await.unwrap();
    assert!(run.counts.get("expired") >= 2 && run.counts.get("quiet") >= 1 && run.counts.get("notified") >= 1);
    let c = &mut *run.tx;
    let row = "SELECT CONCAT(status, '|', COALESCE(verification_note, ''), '|', updated_by_id) FROM mentor_application WHERE id = ?";
    let rejected = format!("REJECTED|{APPLICATION_NOTE}|{system}");
    assert_eq!(text(c, row, &fresh_app).await.unwrap(), rejected);
    assert_eq!(text(c, row, &old_app).await.unwrap(), rejected);
    let status = "SELECT status FROM mentor_application WHERE id = ?";
    assert_eq!(text(c, status, &open_app).await.as_deref(), Some("PENDING"));
    assert_eq!(text(c, status, &approved_app).await.as_deref(), Some("APPROVED"));
    let told = notes(c, &fresh).await;
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].0, "Mentor Application Expired");
    assert!(told[0].1.starts_with("Your IG_MENTOR mentor application expired"), "{}", told[0].1);
    assert!(notes(c, &old).await.is_empty(), "a backlog row is not told");

    run.counts = Counts::default();
    Applications.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("expired"), 0);
    assert_eq!(notes(&mut run.tx, &fresh).await.len(), 1);
    run.finish().await.unwrap();
}

async fn grant(c: &mut MySqlConnection, app: &str, by: &str, expires: Option<NaiveDateTime>) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO mentor_scope_grant (id, scope_type, is_active, granted_by, granted_at, application_id, expires_at) \
         VALUES (?, 'CAMPUS_MENTOR', 1, ?, UTC_TIMESTAMP(), ?, ?)",
    )
    .bind(&id)
    .bind(by)
    .bind(app)
    .bind(expires)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn an_expired_grant_revokes_its_application_and_the_mentor_is_told() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let now = run.now;
    let c = &mut *run.tx;
    let system = user(c, "WJX System").await;
    let gone = user(c, "WJX Expired").await;
    hold(c, &gone, "Mentor").await;
    let gone_app = application(c, &gone, "APPROVED", None).await;
    let gone_grant = grant(c, &gone_app, &system, Some(now - TimeDelta::hours(3))).await;
    let kept = user(c, "WJX Kept").await;
    hold(c, &kept, "Mentor").await;
    let kept_app = application(c, &kept, "APPROVED", None).await;
    let kept_grant = grant(c, &kept_app, &system, Some(now + TimeDelta::days(3))).await;
    grant(c, &kept_app, &system, None).await;

    run.core = with_system(&t.env.core, Some(&system));
    Grants.work(&mut run).await.unwrap();
    assert!(run.counts.get("revoked") >= 1 && run.counts.get("notified") >= 1, "{}", run.counts);
    let c = &mut *run.tx;
    let status = "SELECT status FROM mentor_application WHERE id = ?";
    assert_eq!(text(c, status, &gone_app).await.as_deref(), Some("GRANT_REVOKED"));
    let note = text(c, "SELECT verification_note FROM mentor_application WHERE id = ?", &gone_app).await;
    assert_eq!(note.as_deref(), Some(mentors::review::grants::EXPIRED_NOTE));
    assert_eq!(text(c, status, &kept_app).await.as_deref(), Some("APPROVED"));
    let active = "SELECT is_active + 0 FROM mentor_scope_grant WHERE id = ?";
    assert_eq!((number(c, active, &gone_grant).await, number(c, active, &kept_grant).await), (0, 1));
    let role = "SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id \
                WHERE l.user_id = ? AND r.title = 'Mentor'";
    assert_eq!((number(c, role, &gone).await, number(c, role, &kept).await), (0, 1));
    let told = notes(c, &gone).await;
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].0, "Mentor Scope Grant Expired");
    assert!(told[0].1.starts_with("Your CAMPUS_MENTOR mentor authority has expired"), "{}", told[0].1);
    assert!(notes(c, &kept).await.is_empty(), "a live grant is not told");

    run.counts = Counts::default();
    Grants.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("revoked"), 0);
    run.finish().await.unwrap();
}

async fn company_job(c: &mut MySqlConnection, company: &str, by: &str, status: &str, expires: NaiveDateTime) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO company_jobs (id, company_id, title, job_type, status, expires_at, created_by) \
         VALUES (?, ?, 'WJX Engineer', 'Remote', ?, ?, ?)",
    )
    .bind(&id)
    .bind(company)
    .bind(status)
    .bind(expires)
    .bind(by)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn an_active_posting_past_its_expiry_expires_and_its_author_is_told() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let now = run.now;
    let c = &mut *run.tx;
    let system = user(c, "WJX System").await;
    let author = user(c, "WJX Author").await;
    let company = id();
    sqlx::query("INSERT INTO company (id, company_user_id, name, description, slug) VALUES (?, ?, 'WJX Co', 'wjx', ?)")
        .bind(&company)
        .bind(&author)
        .bind(&company)
        .execute(&mut *c)
        .await
        .unwrap();
    let fresh = company_job(c, &company, &author, "Active", now - TimeDelta::hours(1)).await;
    let old = company_job(c, &company, &author, "Active", now - TimeDelta::days(4)).await;
    let open = company_job(c, &company, &author, "Active", now + TimeDelta::days(1)).await;
    let draft = company_job(c, &company, &author, "Draft", now - TimeDelta::hours(1)).await;

    run.core = with_system(&t.env.core, Some(&system));
    StaleJobs.work(&mut run).await.unwrap();
    assert!(run.counts.get("expired") >= 2 && run.counts.get("notified") >= 1, "{}", run.counts);
    let c = &mut *run.tx;
    let status = "SELECT status FROM company_jobs WHERE id = ?";
    for (id, s) in [(&fresh, "Expired"), (&old, "Expired"), (&open, "Active"), (&draft, "Draft")] {
        assert_eq!(text(c, status, id).await.as_deref(), Some(s));
    }
    let told = notes(c, &author).await;
    assert_eq!(told.len(), 1, "only the fresh expiry is told: {told:?}");
    assert_eq!(told[0].0, "Job Posting Expired");
    assert!(told[0].1.contains("\"WJX Engineer\" has expired"));

    run.counts = Counts::default();
    StaleJobs.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("expired"), 0);
    run.finish().await.unwrap();
}
