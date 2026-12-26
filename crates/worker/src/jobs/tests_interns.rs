//! The intern jobs on their own rows, each in a dry run: the rule, then a
//! second run that changes nothing.

use chrono::{NaiveDate, TimeDelta};
use interns::reviews::window;
use platform::time::now_micros;
use sqlx::MySqlConnection;

use super::fixtures::{db, hold, id, member, notes, team, text, user};
use super::interns::{DailyStatus, ReviewWindow, TaskDeadlines, TenureEnd};
use super::sweep::{Counts, Sweep};

const STATUS: &str = "SELECT intern_status FROM user_intern_team_link WHERE id = ?";
const PREVIOUS: &str = "SELECT previous_intern_status FROM user_intern_team_link WHERE id = ?";

/// An intern holding `role` (or none) with a membership of `team`.
async fn intern(
    c: &mut MySqlConnection,
    team: &str,
    role: Option<&str>,
    status: &str,
    previous: Option<&str>,
    tenure: (NaiveDate, NaiveDate),
) -> (String, String) {
    let u = user(c, "WJX Intern").await;
    if let Some(role) = role {
        hold(c, &u, role).await;
    }
    let link = member(c, team, &u, status, previous, tenure).await;
    (u, link)
}

async fn leave(c: &mut MySqlConnection, user: &str, kind: &str, status: &str, day: NaiveDate) {
    sqlx::query(
        "INSERT INTO intern_leave_request (id, user_id, leave_type, start_date, end_date, duration_days, reason, status, \
         created_at, updated_at, created_by, updated_by) \
         VALUES (?, ?, ?, ?, ?, 1, 'wjx', ?, UTC_TIMESTAMP(), UTC_TIMESTAMP(), ?, ?)",
    )
    .bind(id())
    .bind(user)
    .bind(kind)
    .bind(day)
    .bind(day)
    .bind(status)
    .bind(user)
    .bind(user)
    .execute(&mut *c)
    .await
    .unwrap();
}

#[tokio::test]
async fn approved_leave_puts_a_member_on_leave_and_its_end_gives_the_status_back() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let today = run.today();
    let tenure = (today - TimeDelta::days(30), today + TimeDelta::days(30));
    let c = &mut *run.tx;
    let lead = user(c, "WJX Lead").await;
    let tm = team(c, &lead).await;
    let (sick, sick_link) = intern(c, &tm, Some("Intern"), "AT_RISK", None, tenure).await;
    leave(c, &sick, "SICK", "APPROVED", today).await;
    let (wfh, wfh_link) = intern(c, &tm, Some("Intern"), "ACTIVE", None, tenure).await;
    leave(c, &wfh, "WFH", "APPROVED", today).await;
    let (pending, pending_link) = intern(c, &tm, Some("Intern Lead"), "ACTIVE", None, tenure).await;
    leave(c, &pending, "CASUAL", "PENDING", today).await;
    let (no_role, no_role_link) = intern(c, &tm, None, "ACTIVE", None, tenure).await;
    leave(c, &no_role, "SICK", "APPROVED", today).await;
    let (gone, gone_link) = intern(c, &tm, Some("Intern"), "INACTIVE", None, tenure).await;
    leave(c, &gone, "SICK", "APPROVED", today).await;
    let ended = (today - TimeDelta::days(30), today - TimeDelta::days(1));
    let (late, late_link) = intern(c, &tm, Some("Intern"), "ACTIVE", None, ended).await;
    leave(c, &late, "SICK", "APPROVED", today).await;
    let (_, back_risk) = intern(c, &tm, Some("Intern"), "ON_LEAVE", Some("AT_RISK"), tenure).await;
    let (_, back_odd) = intern(c, &tm, Some("Intern"), "ON_LEAVE", Some("ON_LEAVE"), tenure).await;
    let (yesterday, back_old) = intern(c, &tm, None, "ON_LEAVE", None, tenure).await;
    leave(c, &yesterday, "SICK", "APPROVED", today - TimeDelta::days(1)).await;

    DailyStatus.work(&mut run).await.unwrap();
    assert!(run.counts.get("on_leave") >= 1 && run.counts.get("back") >= 3, "{}", run.counts);
    let c = &mut *run.tx;
    assert_eq!(text(c, STATUS, &sick_link).await.as_deref(), Some("ON_LEAVE"));
    assert_eq!(text(c, PREVIOUS, &sick_link).await.as_deref(), Some("AT_RISK"));
    let reason = text(c, "SELECT status_reason FROM user_intern_team_link WHERE id = ?", &sick_link).await;
    assert_eq!(reason.as_deref(), Some("On approved leave"));
    for (link, kept) in
        [(&wfh_link, "ACTIVE"), (&pending_link, "ACTIVE"), (&no_role_link, "ACTIVE"), (&gone_link, "INACTIVE")]
    {
        assert_eq!(text(c, STATUS, link).await.as_deref(), Some(kept), "{link}");
    }
    assert_eq!(text(c, STATUS, &late_link).await.as_deref(), Some("ACTIVE"), "past its end date");
    for (link, back) in [(&back_risk, "AT_RISK"), (&back_odd, "ACTIVE"), (&back_old, "ACTIVE")] {
        assert_eq!(text(c, STATUS, link).await.as_deref(), Some(back), "{link}");
        assert_eq!(text(c, PREVIOUS, link).await, None);
    }

    run.counts = Counts::default();
    DailyStatus.work(&mut run).await.unwrap();
    assert_eq!((run.counts.get("on_leave"), run.counts.get("back")), (0, 0));
    run.finish().await.unwrap();
}

async fn task(c: &mut MySqlConnection, to: &str, status: &str, deadline: NaiveDate, verified: bool) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO intern_task (id, title, description, assigned_to, category, status, deadline, iso_week, \
         is_verified, created_by, created_at, updated_by, updated_at) \
         VALUES (?, 'WJX', 'wjx', ?, 'wjx', ?, ?, 1, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(to)
    .bind(status)
    .bind(deadline)
    .bind(verified)
    .bind(to)
    .bind(to)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn an_open_task_past_its_deadline_becomes_overdue_unless_it_waits_for_review() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let today = run.today();
    let yesterday = today - TimeDelta::days(1);
    let c = &mut *run.tx;
    let u = user(c, "WJX Intern").await;
    let late = task(c, &u, "NOT_STARTED", yesterday, false).await;
    let review = task(c, &u, "WAITING_FOR_REVIEW", yesterday, false).await;
    let done = task(c, &u, "COMPLETED", yesterday, false).await;
    let due_today = task(c, &u, "IN_PROGRESS", today, false).await;
    let verified = task(c, &u, "IN_PROGRESS", yesterday, true).await;
    // A task whose assignee is gone, as a load without foreign key checks leaves one.
    sqlx::query("SET SESSION foreign_key_checks = 0").execute(&mut *c).await.unwrap();
    let orphan = task(c, "wjx-gone-assignee", "NOT_STARTED", yesterday, false).await;
    sqlx::query("SET SESSION foreign_key_checks = 1").execute(&mut *c).await.unwrap();

    TaskDeadlines.work(&mut run).await.unwrap();
    assert!(run.counts.get("overdue") >= 1);
    let c = &mut *run.tx;
    let status = "SELECT status FROM intern_task WHERE id = ?";
    assert_eq!(text(c, status, &late).await.as_deref(), Some("OVERDUE"));
    for (id, kept) in [
        (&review, "WAITING_FOR_REVIEW"),
        (&done, "COMPLETED"),
        (&due_today, "IN_PROGRESS"),
        (&verified, "IN_PROGRESS"),
        (&orphan, "NOT_STARTED"),
    ] {
        assert_eq!(text(c, status, id).await.as_deref(), Some(kept), "{kept}");
    }
    run.counts = Counts::default();
    TaskDeadlines.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("overdue"), 0);
    run.finish().await.unwrap();
}

async fn review(c: &mut MySqlConnection, user: &str, w: &window::Window, status: &str) {
    sqlx::query(
        "INSERT INTO intern_monthly_review (id, user_id, year, month, period_start, period_end, monthly_review, status, \
         created_by, created_at, updated_by, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, 'wjx', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(id())
    .bind(user)
    .bind(w.year)
    .bind(w.month)
    .bind(w.period_start)
    .bind(w.period_end)
    .bind(status)
    .bind(user)
    .bind(user)
    .execute(&mut *c)
    .await
    .unwrap();
}

#[tokio::test]
async fn the_review_window_tells_members_on_its_first_and_last_day_once() {
    let Some(t) = db().await else { return };
    let w = window::for_month(2025, 10);
    let at = |d: NaiveDate| d.and_hms_opt(6, 0, 0).unwrap();
    let tenure = (w.period_start, w.closes_on + TimeDelta::days(5));

    let mut run = t.run(at(w.opens_on), None).await;
    let c = &mut *run.tx;
    let lead = user(c, "WJX Lead").await;
    let tm = team(c, &lead).await;
    let (open, _) = intern(c, &tm, Some("Intern"), "ACTIVE", None, tenure).await;
    let (no_role, _) = intern(c, &tm, None, "ACTIVE", None, tenure).await;
    ReviewWindow.work(&mut run).await.unwrap();
    assert!(run.counts.get("notified") >= 1);
    assert_eq!(notes(&mut run.tx, &open).await.len(), 1);
    assert!(notes(&mut run.tx, &no_role).await.is_empty(), "no role, no notice");
    run.counts = Counts::default();
    ReviewWindow.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("notified"), 0, "the dedupe key holds");
    assert_eq!(notes(&mut run.tx, &open).await.len(), 1);
    run.finish().await.unwrap();

    let mut run = t.run(at(w.opens_on + TimeDelta::days(1)), None).await;
    let c = &mut *run.tx;
    let lead = user(c, "WJX Lead").await;
    let tm = team(c, &lead).await;
    intern(c, &tm, Some("Intern"), "ACTIVE", None, tenure).await;
    ReviewWindow.work(&mut run).await.unwrap();
    assert_eq!(run.counts.to_string(), "nothing", "a middle day does nothing");
    run.finish().await.unwrap();

    let mut run = t.run(at(w.closes_on), None).await;
    let c = &mut *run.tx;
    let lead = user(c, "WJX Lead").await;
    let tm = team(c, &lead).await;
    let (none, _) = intern(c, &tm, Some("Intern"), "ACTIVE", None, tenure).await;
    let (rejected, _) = intern(c, &tm, Some("Intern"), "AT_RISK", None, tenure).await;
    review(c, &rejected, &w, "REJECTED").await;
    let (pending, _) = intern(c, &tm, Some("Intern"), "ACTIVE", None, tenure).await;
    review(c, &pending, &w, "PENDING").await;
    let (gone, _) = intern(c, &tm, Some("Intern"), "INACTIVE", None, tenure).await;
    ReviewWindow.work(&mut run).await.unwrap();
    let c = &mut *run.tx;
    assert_eq!((notes(c, &none).await.len(), notes(c, &rejected).await.len()), (1, 1));
    assert!(notes(c, &pending).await.is_empty() && notes(c, &gone).await.is_empty());
    run.counts = Counts::default();
    ReviewWindow.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("notified"), 0);
    run.finish().await.unwrap();
}

#[tokio::test]
async fn an_ended_tenure_becomes_inactive_once_and_its_lead_is_told() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let today = run.today();
    let c = &mut *run.tx;
    let system = user(c, "WJX System").await;
    let lead = user(c, "WJX Lead").await;
    hold(c, &lead, "Intern Lead").await;
    let tm = team(c, &lead).await;
    member(c, &tm, &lead, "ACTIVE", None, (today - TimeDelta::days(90), today + TimeDelta::days(90))).await;
    let yesterday = (today - TimeDelta::days(60), today - TimeDelta::days(1));
    let (fresh, fresh_link) = intern(c, &tm, Some("Intern"), "AT_RISK", None, yesterday).await;
    // An Admin's own tenure end is not told to them.
    hold(c, &fresh, "Admins").await;
    let long_ago = (today - TimeDelta::days(60), today - TimeDelta::days(10));
    let (_, old_link) = intern(c, &tm, Some("Intern"), "ACTIVE", None, long_ago).await;
    let (_, no_role_link) = intern(c, &tm, None, "ACTIVE", None, yesterday).await;
    let (_, working_link) = intern(c, &tm, Some("Intern"), "ACTIVE", None, (today - TimeDelta::days(5), today)).await;

    let refused = TenureEnd.work(&mut run).await.unwrap_err().to_string();
    assert!(refused.contains("SYSTEM_ADMIN_ID is not set"), "{refused}");
    run.core = super::fixtures::with_system(&t.env.core, Some(&system));
    TenureEnd.work(&mut run).await.unwrap();
    assert!(run.counts.get("ended") >= 2 && run.counts.get("quiet") >= 1 && run.counts.get("notified") >= 1);
    let c = &mut *run.tx;
    for link in [&fresh_link, &old_link] {
        assert_eq!(text(c, STATUS, link).await.as_deref(), Some("INACTIVE"));
    }
    for link in [&no_role_link, &working_link] {
        assert_eq!(text(c, STATUS, link).await.as_deref(), Some("ACTIVE"));
    }
    let history: (String, String, Option<String>) = sqlx::query_as(
        "SELECT action_by, action_by_role, reason FROM intern_history WHERE entity_id = ? AND action = 'TENURE_ENDED'",
    )
    .bind(&fresh_link)
    .fetch_one(&mut *c)
    .await
    .unwrap();
    assert_eq!((history.0.as_str(), history.1.as_str()), (system.as_str(), "SYSTEM"));
    assert!(history.2.unwrap().starts_with("Tenure ended on "));
    let told = notes(c, &lead).await;
    assert_eq!(told.len(), 1, "the lead hears of the fresh end only: {told:?}");
    assert!(notes(c, &fresh).await.is_empty(), "the intern is left out");

    run.counts = Counts::default();
    TenureEnd.work(&mut run).await.unwrap();
    assert_eq!((run.counts.get("ended"), run.counts.get("notified")), (0, 0));
    assert_eq!(notes(&mut run.tx, &lead).await.len(), 1);
    assert!(now_micros() >= run.now);
    run.finish().await.unwrap();
}
