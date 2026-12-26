//! The aggregate, alumni, event and push log jobs on their own rows: the
//! rule, then a second run that changes nothing.

use chrono::{Datelike, NaiveDateTime, TimeDelta};
use sqlx::MySqlConnection;

use super::aggregates::{CircleAggregates, OrgAggregates};
use super::alumni::Alumni;
use super::events::EventStatuses;
use super::fixtures::{MARK, db, id, number, text, user};
use super::push_logs::{PurgePushLogs, RETENTION_DAYS};
use super::sweep::{Counts, Mode, Sweep, once};

async fn org(c: &mut MySqlConnection, by: &str, kind: &str, cached: i64) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO organization (id, title, code, org_type, cached_total_karma, cached_member_count, updated_by, \
         updated_at, created_by, created_at) VALUES (?, 'WJX Org', ?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(&id[4..16])
    .bind(kind)
    .bind(cached)
    .bind(cached)
    .bind(by)
    .bind(by)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

async fn link(
    c: &mut MySqlConnection,
    user: &str,
    org: &str,
    verified: bool,
    year: &str,
    alumni: Option<bool>,
) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, graduation_year, is_alumni, created_by, \
         created_at) VALUES (?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(user)
    .bind(org)
    .bind(verified)
    .bind(year)
    .bind(alumni)
    .bind(user)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

async fn wallet(c: &mut MySqlConnection, user: &str, karma: i64) {
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma, updated_by, updated_at, created_by, created_at) \
         VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(id())
    .bind(user)
    .bind(karma)
    .bind(user)
    .bind(user)
    .execute(&mut *c)
    .await
    .unwrap();
}

#[tokio::test]
async fn org_totals_count_verified_members_once_with_their_wallets() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let c = &mut *run.tx;
    let (ann, bob, dan, other) =
        (user(c, "WJX A").await, user(c, "WJX B").await, user(c, "WJX D").await, user(c, "WJX Other").await);
    let o = org(c, &ann, "College", 999).await;
    let empty = org(c, &ann, "Company", 5).await;
    wallet(c, &ann, 10).await;
    wallet(c, &bob, 20).await;
    wallet(c, &other, 100).await;
    link(c, &ann, &o, true, "", None).await;
    link(c, &ann, &o, true, "", None).await;
    link(c, &bob, &o, true, "", None).await;
    link(c, &dan, &o, true, "", None).await;
    link(c, &other, &o, false, "", None).await;

    OrgAggregates.work(&mut run).await.unwrap();
    assert!(run.counts.get("updated") >= 2);
    let c = &mut *run.tx;
    let totals = "SELECT cached_total_karma * 1000 + cached_member_count FROM organization WHERE id = ?";
    assert_eq!(number(c, totals, &o).await, 30 * 1000 + 3);
    assert_eq!(number(c, totals, &empty).await, 0);
    run.counts = Counts::default();
    OrgAggregates.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("updated"), 0);
    run.finish().await.unwrap();
}

async fn karma(c: &mut MySqlConnection, user: &str, task: &str, points: i64, approved: bool) {
    sqlx::query(
        "INSERT INTO karma_activity_log (id, user_id, task_id, karma, appraiser_approved, updated_by, updated_at, \
         created_by, created_at) VALUES (?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(id())
    .bind(user)
    .bind(task)
    .bind(points)
    .bind(approved)
    .bind(user)
    .bind(user)
    .execute(&mut *c)
    .await
    .unwrap();
}

/// A circle created at `at` (now when `None`), with id `id`.
async fn circle_as(c: &mut MySqlConnection, id: String, by: &str, ig: &str, at: Option<&str>) -> String {
    sqlx::query(
        "INSERT INTO learning_circle (id, title, description, ig_id, cached_total_karma, cached_rank, updated_at, \
         created_by, created_at) VALUES (?, 'WJX', 'wjx', ?, 7, 7, UTC_TIMESTAMP(), ?, COALESCE(?, UTC_TIMESTAMP()))",
    )
    .bind(&id)
    .bind(ig)
    .bind(by)
    .bind(at)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

async fn circle(c: &mut MySqlConnection, by: &str, ig: &str) -> String {
    circle_as(c, id(), by, ig, None).await
}

async fn join(c: &mut MySqlConnection, user: &str, circle: &str, accepted: bool) {
    sqlx::query("INSERT INTO user_circle_link (id, user_id, circle_id, accepted, created_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP())")
        .bind(id())
        .bind(user)
        .bind(circle)
        .bind(accepted)
        .execute(&mut *c)
        .await
        .unwrap();
}

#[tokio::test]
async fn circle_totals_count_accepted_members_approved_ig_karma_and_rank_every_circle() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let c = &mut *run.tx;
    let (task, ig): (String, String) =
        sqlx::query_as("SELECT id, ig_id FROM task_list WHERE ig_id IS NOT NULL ORDER BY id LIMIT 1")
            .fetch_one(&mut *c)
            .await
            .unwrap();
    let other_task: String = sqlx::query_scalar("SELECT id FROM task_list WHERE ig_id IS NULL OR ig_id <> ? LIMIT 1")
        .bind(&ig)
        .fetch_one(&mut *c)
        .await
        .unwrap();
    let (ann, bob) = (user(c, "WJX A").await, user(c, "WJX B").await);
    let full = circle(c, &ann, &ig).await;
    let none = circle(c, &ann, &ig).await;
    // Equal karma ranks by creation, then id (W5-CEL-14): ids that sort the other way.
    let tail = || uuid::Uuid::new_v4().simple().to_string()[..28].to_owned();
    let older = circle_as(c, format!("wjx-zzzz{}", tail()), &ann, &ig, Some("2001-01-01 00:00:00")).await;
    let newer = circle_as(c, format!("wjx-0000{}", tail()), &ann, &ig, None).await;
    join(c, &ann, &full, true).await;
    join(c, &bob, &full, false).await;
    karma(c, &ann, &task, 50, true).await;
    karma(c, &ann, &task, 7, false).await;
    karma(c, &ann, &other_task, 9, true).await;
    karma(c, &bob, &task, 40, true).await;

    CircleAggregates.work(&mut run).await.unwrap();
    assert!(run.counts.get("updated") >= 2);
    let c = &mut *run.tx;
    let total = "SELECT cached_total_karma FROM learning_circle WHERE id = ?";
    assert_eq!((number(c, total, &full).await, number(c, total, &none).await), (50, 0));
    let rank = "SELECT cached_rank FROM learning_circle WHERE id = ?";
    assert!(number(c, rank, &full).await < number(c, rank, &none).await);
    assert!(number(c, rank, &older).await < number(c, rank, &newer).await, "ties rank by created_at");
    let (n, distinct, low, high): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(DISTINCT cached_rank), MIN(cached_rank), MAX(cached_rank) FROM learning_circle",
    )
    .fetch_one(&mut *c)
    .await
    .unwrap();
    assert_eq!((distinct, low, high), (n, 1, n), "ranks are 1..n");
    run.counts = Counts::default();
    CircleAggregates.work(&mut run).await.unwrap();
    assert_eq!(run.counts.get("updated"), 0);
    run.finish().await.unwrap();
}

#[tokio::test]
async fn a_college_link_past_its_graduation_year_is_alumni_and_a_later_one_is_not() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let year = run.now.year();
    let (last, next, this) = ((year - 1).to_string(), (year + 1).to_string(), year.to_string());
    let c = &mut *run.tx;
    let u = user(c, "WJX Grad").await;
    let college = org(c, &u, "College", 0).await;
    let company = org(c, &u, "Company", 0).await;
    let graduated = link(c, &u, &college, true, &last, Some(false)).await;
    let unset = link(c, &u, &college, true, &last, None).await;
    let studying = link(c, &u, &college, true, &next, Some(true)).await;
    let current = link(c, &u, &college, true, &this, None).await;
    let junk = link(c, &u, &college, true, "19x5", Some(false)).await;
    let work = link(c, &u, &company, true, &last, Some(false)).await;

    Alumni.work(&mut run).await.unwrap();
    assert!(run.counts.get("alumni") >= 2 && run.counts.get("students") >= 1);
    let c = &mut *run.tx;
    let alumni = "SELECT is_alumni + 0 FROM user_organization_link WHERE id = ?";
    for (id, want) in [(&graduated, 1), (&unset, 1), (&studying, 0), (&junk, 0), (&work, 0)] {
        assert_eq!(number(c, alumni, id).await, want, "{id}");
    }
    let raw = "SELECT CAST(is_alumni AS CHAR) FROM user_organization_link WHERE id = ?";
    assert_eq!(text(c, raw, &current).await, None);
    run.counts = Counts::default();
    Alumni.work(&mut run).await.unwrap();
    assert_eq!((run.counts.get("alumni"), run.counts.get("students")), (0, 0));
    run.finish().await.unwrap();
}

async fn event(
    c: &mut MySqlConnection,
    by: &str,
    status: &str,
    (start, end): (NaiveDateTime, NaiveDateTime),
    deleted: bool,
) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO events (id, title, status, start_datetime, end_datetime, deleted_at, organiser_type, updated_by, \
         updated_at, created_by, created_at) VALUES (?, ?, ?, ?, ?, IF(?, UTC_TIMESTAMP(), NULL), 'admin', ?, \
         UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(format!("{MARK}event"))
    .bind(status)
    .bind(start)
    .bind(end)
    .bind(deleted)
    .bind(by)
    .bind(by)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn an_event_that_ended_completes_in_one_run_and_a_started_one_goes_ongoing() {
    let Some(t) = db().await else { return };
    let mut run = t.now().await;
    let now = run.now;
    let h = TimeDelta::hours;
    let c = &mut *run.tx;
    let u = user(c, "WJX Organiser").await;
    let ended = event(c, &u, "published", (now - h(3), now - h(1)), false).await;
    let ongoing_ended = event(c, &u, "ongoing", (now - h(3), now - h(1)), false).await;
    let started = event(c, &u, "published", (now - h(1), now + h(1)), false).await;
    let later = event(c, &u, "published", (now + h(1), now + h(2)), false).await;
    let deleted = event(c, &u, "published", (now - h(3), now - h(1)), true).await;
    let draft = event(c, &u, "draft", (now - h(3), now - h(1)), false).await;

    EventStatuses.work(&mut run).await.unwrap();
    assert!(run.counts.get("completed") >= 2 && run.counts.get("ongoing") >= 1);
    let c = &mut *run.tx;
    let status = "SELECT status FROM events WHERE id = ?";
    for (id, want) in [
        (&ended, "completed"),
        (&ongoing_ended, "completed"),
        (&started, "ongoing"),
        (&later, "published"),
        (&deleted, "published"),
        (&draft, "draft"),
    ] {
        assert_eq!(text(c, status, id).await.as_deref(), Some(want), "{id}");
    }
    run.counts = Counts::default();
    EventStatuses.work(&mut run).await.unwrap();
    assert_eq!((run.counts.get("completed"), run.counts.get("ongoing")), (0, 0));
    run.finish().await.unwrap();
}

async fn push_log(c: &mut MySqlConnection, user: &str, at: NaiveDateTime) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO push_delivery_log (id, user_id, source, kind, dedupe_key, status, title, body, created_at) \
         VALUES (?, ?, 'wjx', 'WJX', ?, 'sent', 'WJX', 'wjx', ?)",
    )
    .bind(&id)
    .bind(user)
    .bind(&id)
    .bind(at)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn push_logs_older_than_ninety_days_are_purged() {
    let Some(t) = db().await else { return };
    let core = &t.env.core;
    let mut c = core.pool.acquire().await.unwrap();
    let now = platform::time::now_micros();
    let u = user(&mut c, "WJX Push").await;
    let old = push_log(&mut c, &u, now - TimeDelta::days(RETENTION_DAYS) - TimeDelta::hours(1)).await;
    let older = push_log(&mut c, &u, now - TimeDelta::days(400)).await;
    let kept = push_log(&mut c, &u, now - TimeDelta::days(RETENTION_DAYS) + TimeDelta::hours(1)).await;
    let left = "SELECT COUNT(*) FROM push_delivery_log WHERE user_id = ?";

    let dry = once(&PurgePushLogs, core, Mode::DryRun).await.unwrap();
    let after_dry = number(&mut c, left, &u).await;
    let applied = once(&PurgePushLogs, core, Mode::Apply).await.unwrap();
    let rows: Vec<String> = sqlx::query_scalar("SELECT id FROM push_delivery_log WHERE user_id = ?")
        .bind(&u)
        .fetch_all(&mut *c)
        .await
        .unwrap();
    let again = once(&PurgePushLogs, core, Mode::Apply).await.unwrap();
    sqlx::query("DELETE FROM push_delivery_log WHERE user_id = ?").bind(&u).execute(&mut *c).await.unwrap();
    sqlx::query("DELETE FROM `user` WHERE id = ?").bind(&u).execute(&mut *c).await.unwrap();
    assert!(dry.get("purged") >= 2 && after_dry == 3, "the dry run counts and keeps: {dry}");
    assert!(applied.get("purged") >= 2);
    assert_eq!(rows, [kept], "{old} and {older} are gone");
    assert_eq!(again.get("purged"), 0);
}
