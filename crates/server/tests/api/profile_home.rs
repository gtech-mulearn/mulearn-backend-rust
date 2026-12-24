//! The learner home: the summary and the streak of a throwaway learner
//! whose karma logs, circles and meetings the test writes (W3-ENH-11,
//! W3-ENH-13), the rank against the profile's (W3-ENH-12), and a caller
//! whose account goes inside the token cache window.

use chrono::{Duration, NaiveDate, NaiveDateTime, Utc};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{
    Fixture, ON_BOARD, TestApp, adding_accounts, drop_account, pick, settled, suspended, throwaway, token,
};

const SUMMARY: &str = "dashboard/home/learner/summary/";
const STREAK: &str = "dashboard/home/learner/streak/";

/// Postings `public/jobs/` lists, written apart from `platform::jobs`.
const LISTED_JOBS: &str = "SELECT COUNT(*) FROM company_jobs j JOIN company c ON c.id = j.company_id
    WHERE j.status = 'Active' AND j.is_deleted = 0 AND c.status = 'verified'
      AND (j.expires_at IS NULL OR j.expires_at >= UTC_TIMESTAMP(6))";

async fn listed_jobs(pool: &MySqlPool) -> i64 {
    sqlx::query_scalar(LISTED_JOBS).fetch_one(pool).await.unwrap()
}

/// Adds a karma log of `user` and returns its id.
async fn log(pool: &MySqlPool, user: &Fixture, karma: i32, approved: Option<bool>, at: NaiveDateTime) -> String {
    let task: String = sqlx::query_scalar("SELECT id FROM task_list WHERE ig_id IS NULL ORDER BY id LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, updated_by, updated_at,
                                         created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(karma)
    .bind(task)
    .bind(approved)
    .bind(&user.id)
    .bind(at)
    .bind(&user.id)
    .bind(at)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn drop_log(pool: &MySqlPool, id: &str) {
    sqlx::query("DELETE FROM karma_activity_log WHERE id = ?").bind(id).execute(pool).await.unwrap();
}

/// Links `user` to a circle with no college (so no campus page counts it).
async fn join(pool: &MySqlPool, user: &Fixture, offset: u32, accepted: Option<bool>) -> (String, String) {
    let sql = format!("SELECT id, title FROM learning_circle WHERE org_id IS NULL ORDER BY id LIMIT 1 OFFSET {offset}");
    let circle: (String, String) = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap();
    sqlx::query(
        "INSERT INTO user_circle_link (id, user_id, circle_id, accepted, created_at)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(&circle.0)
    .bind(accepted)
    .execute(pool)
    .await
    .unwrap();
    circle
}

/// Adds a meeting of `circle` at `at` and returns its id.
async fn meeting(pool: &MySqlPool, user: &Fixture, circle: &str, title: &str, at: NaiveDateTime) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO circle_meeting_log (id, circle_id, meet_code, title, description, mode, coord_x, coord_y,
                                         meet_place, meet_link, meet_time, duration, created_by, created_at, updated_at)
         VALUES (?, ?, 'w3home', ?, '', 'online', 0, 0, '', 'https://meet.test/x', ?, 45, ?, UTC_TIMESTAMP(),
                 UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(circle)
    .bind(title)
    .bind(at)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

fn at(day: NaiveDate, h: u32, m: u32, s: u32) -> NaiveDateTime {
    day.and_hms_opt(h, m, s).unwrap()
}

/// The summary's body, once its job count equals the SQL count (other tests
/// add postings meanwhile).
async fn summary(t: &TestApp, tok: &str) -> Value {
    let (res, _) = settled(
        || listed_jobs(&t.pool),
        || async {
            let res = t.get(SUMMARY, Some(tok)).await;
            let jobs = res.json["response"]["quick_action_counts"]["job_openings"].as_i64().unwrap_or(-1);
            (res, jobs)
        },
    )
    .await;
    res.json
}

fn streak_body(days: u32, dates: &[NaiveDate]) -> Value {
    json!({
        "hasError": false, "statusCode": 200,
        "message": {"general": ["Learner streak fetched successfully"]},
        "response": {
            "streak_days": days,
            "last_activity_at": dates.first().map(ToString::to_string),
            "activity_dates": dates.iter().map(ToString::to_string).collect::<Vec<_>>(),
        },
    })
}

#[tokio::test]
async fn summary_and_streak_of_a_learner() {
    let _adding = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let user = throwaway(pool, "home").await;
    let tok = token(&user);
    let now = Utc::now().naive_utc();
    let today = now.date();
    let ago = |n: i64| today - Duration::days(n);

    // Approved days: today (at midnight), yesterday (its last second), 2, 4 and 10 days ago.
    let first = log(pool, &user, 3, Some(true), at(today, 0, 0, 0)).await;
    let late = log(pool, &user, 2, Some(true), at(ago(1), 23, 59, 59)).await;
    log(pool, &user, 1, Some(true), at(ago(2), 12, 0, 0)).await;
    log(pool, &user, 5, Some(true), at(ago(4), 12, 0, 0)).await;
    log(pool, &user, 11, Some(true), at(ago(10), 12, 0, 0)).await;
    // Not counted: a pending log in the gap, a rejected one today.
    log(pool, &user, 0, None, at(ago(3), 12, 0, 0)).await;
    log(pool, &user, 7, Some(false), at(today, 0, 0, 0)).await;

    let (circle, circle_name) = join(pool, &user, 0, Some(true)).await;
    let (other, _) = join(pool, &user, 1, Some(false)).await;
    // DATETIME holds whole seconds (MySQL rounds a fraction).
    let soon = platform::time::whole_second(now + Duration::days(2));
    let next = meeting(pool, &user, &circle, "Next", soon).await;
    meeting(pool, &user, &circle, "Later", soon + Duration::days(3)).await;
    meeting(pool, &user, &circle, "Past", now - Duration::days(1)).await;
    meeting(pool, &user, &other, "Not accepted", now + Duration::hours(1)).await;

    let dates = [today, ago(1), ago(2), ago(4), ago(10)];
    let streak = t.get(STREAK, Some(&tok)).await;
    let got = summary(&t, &tok).await;
    let jobs = listed_jobs(pool).await;
    let own = t.get("dashboard/profile/user-profile/", Some(&tok)).await;

    sqlx::query("DELETE FROM circle_meeting_log WHERE created_by = ?").bind(&user.id).execute(pool).await.unwrap();
    drop_log(pool, &first).await;
    let from_yesterday = t.get(STREAK, Some(&tok)).await;
    let summary_yesterday = summary(&t, &tok).await;
    drop_log(pool, &late).await;
    let lapsed = t.get(STREAK, Some(&tok)).await;
    drop_account(pool, &user).await;

    assert_eq!(streak.json, streak_body(3, &dates), "the pending log does not fill the gap (W3-ENH-11)");
    assert_eq!(own.ok()["rank"], Value::Null, "no wallet, no rank on the profile either");
    assert_eq!(
        got,
        json!({
            "hasError": false, "statusCode": 200,
            "message": {"general": ["Learner dashboard summary fetched successfully"]},
            "response": {
                "stats": {"weekly_karma": 11, "total_karma": 0, "rank": null, "active_circles": 1, "streak_days": 3},
                "next_meeting": {
                    "id": next, "circle_id": circle, "circle_name": circle_name, "title": "Next",
                    "starts_at": format!("{}+00:00", soon.format("%Y-%m-%dT%H:%M:%S")), "duration_minutes": 45,
                    "meeting_link": "https://meet.test/x", "rsvp_status": "joined",
                },
                "quick_action_counts": {"circles": 1, "leaderboard_rank": null, "job_openings": jobs},
            },
        }),
        "approved karma of the last 7 days only; listed postings only (W3-ENH-13)"
    );
    assert_eq!(from_yesterday.json, streak_body(2, &dates[1..]), "a run ending yesterday still counts");
    assert_eq!(summary_yesterday["response"]["stats"]["streak_days"], 2);
    assert_eq!(summary_yesterday["response"]["next_meeting"], Value::Null);
    assert_eq!(lapsed.json, streak_body(0, &dates[2..]), "a run ending two days ago has lapsed");
}

#[tokio::test]
async fn rank_is_the_profile_rank() {
    let Some(t) = TestApp::start().await else { return };
    let student = pick(&t.pool, ON_BOARD, 11).await;
    let mentor = pick(
        &t.pool,
        "u.suspended_at IS NULL AND u.suspended_by IS NULL
         AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                     WHERE rl.user_id = u.id AND r.title = 'Mentor' AND rl.verified = 1)
         AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)",
        3,
    )
    .await;
    for user in [student, mentor] {
        let tok = token(&user);
        let home = t.get(SUMMARY, Some(&tok)).await;
        let profile = t.get("dashboard/profile/user-profile/", Some(&tok)).await;
        let (home, profile) = (home.ok(), profile.ok());
        assert!(profile["rank"].is_u64(), "{profile}");
        assert_eq!(home["stats"]["rank"], profile["rank"], "{}", user.muid);
        assert_eq!(home["quick_action_counts"]["leaderboard_rank"], profile["rank"]);
        let karma = if profile["karma"].is_null() { json!(0) } else { profile["karma"].clone() };
        assert_eq!(home["stats"]["total_karma"], karma);
    }
}

#[tokio::test]
async fn an_account_gone_meanwhile_is_401() {
    let _adding = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let user = throwaway(&t.pool, "home-gone").await;
    let tok = token(&user);
    t.get(SUMMARY, Some(&tok)).await.ok();
    t.get(STREAK, Some(&tok)).await.ok();
    suspended(&t.pool, &user.id, true).await;
    let summary = t.get(SUMMARY, Some(&tok)).await;
    let streak = t.get(STREAK, Some(&tok)).await;
    drop_account(&t.pool, &user).await;
    let gone = json!({
        "hasError": true, "statusCode": 401,
        "message": {"general": ["User not found"], "error_code": "USER_NOT_FOUND"},
        "response": {},
    });
    for res in [summary, streak] {
        assert_eq!((res.status.as_u16(), &res.json), (401, &gone));
    }
}

#[tokio::test]
async fn both_need_a_login() {
    let Some(t) = TestApp::start().await else { return };
    for path in [SUMMARY, STREAK] {
        let res = t.get(path, None).await;
        assert_eq!((res.status.as_u16(), &res.json["statusCode"]), (403, &json!(1000)), "{path}");
    }
}
