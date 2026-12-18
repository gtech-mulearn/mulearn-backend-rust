//! The dashboard calendar: its window, the refused-token answer (ADR 0031),
//! events by the one visibility rule (ADR 0030) and a mentor's own sessions
//! in the shared buckets (ADR 0029).

use std::collections::BTreeMap;

use axum::http::StatusCode;
use serde_json::Value;
use sqlx::MySqlPool;

use calendar::buckets::Bucket;
use calendar::dashboard::{event_buckets, is_mentor};
use calendar::sessions::{self, Links};
use chrono::NaiveDate;
use events::visibility::Viewer;
use platform::sql::Arg;

use crate::common::{Fixture, Pending, TestApp, pick, token, visible_events};

type Buckets = BTreeMap<String, Vec<String>>;

const BUCKETS: [&str; 3] = ["upcoming", "ongoing", "completed"];

async fn buckets(pool: &MySqlPool, sql: String) -> Buckets {
    capped(pool, sql, 100).await
}

async fn capped(pool: &MySqlPool, sql: String, cap: usize) -> Buckets {
    let rows: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(pool).await.unwrap();
    let mut out: Buckets = BUCKETS.iter().map(|b| ((*b).to_owned(), Vec::new())).collect();
    for (bucket, id) in rows {
        let list = out.get_mut(&bucket).unwrap();
        if list.len() < cap {
            list.push(id);
        }
    }
    out
}

/// Events `user` may see overlapping `[start, end)`, by bucket, at most `cap` each.
async fn seen_events(pool: &MySqlPool, user: Option<&str>, (start, end): (&str, &str), cap: usize) -> Buckets {
    capped(
        pool,
        format!(
            "SELECT CASE e.status WHEN 'published' THEN 'upcoming' ELSE e.status END, e.id FROM events e
             WHERE e.deleted_at IS NULL AND e.status IN ('published', 'ongoing', 'completed') AND {}
               AND e.start_datetime < '{end}' AND e.end_datetime > '{start}'
             ORDER BY e.start_datetime, e.id",
            visible_events(user)
        ),
        cap,
    )
    .await
}

/// Global events overlapping `[start, end)`, by bucket.
async fn global_events(pool: &MySqlPool, start: &str, end: &str) -> Buckets {
    seen_events(pool, None, (start, end), 100).await
}

/// Sessions `user` leads as MENTOR overlapping `[start, end)`, by bucket.
async fn led_sessions(pool: &MySqlPool, user: &str, start: &str, end: &str) -> Buckets {
    buckets(
        pool,
        format!(
            "SELECT CASE WHEN s.status = 'SCHEDULED' AND s.starts_at > UTC_TIMESTAMP() THEN 'upcoming'
                         WHEN s.status = 'SCHEDULED' THEN 'ongoing' ELSE 'completed' END, s.id
             FROM mentorship_session s
             WHERE s.id IN (SELECT session_id FROM mentorship_session_user_link
                            WHERE user_id = '{user}' AND participant_role = 'MENTOR')
               AND s.is_deleted = 0 AND s.status IN ('SCHEDULED', 'COMPLETED', 'CANCELLED', 'REJECTED')
               AND s.starts_at < '{end}' AND s.ends_at > '{start}'
             ORDER BY s.starts_at, s.id"
        ),
    )
    .await
}

fn got(part: &Value) -> Buckets {
    BUCKETS
        .iter()
        .map(|b| {
            (
                (*b).to_owned(),
                part[b].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect(),
            )
        })
        .collect()
}

fn empty(b: &Buckets) -> bool {
    b.values().all(Vec::is_empty)
}

#[tokio::test]
async fn window_and_token_checks() {
    let Some(t) = TestApp::start().await else { return };
    let path = "dashboard/calendar/events/";
    t.get(path, None).await.assert_bad("Please provide either (month) OR (start_date and end_date).");
    t.get(&format!("{path}?month=smarch"), None).await.assert_bad("Invalid month provided.");
    t.get(&format!("{path}?month=dec&year=9999"), None).await.assert_bad("Invalid year provided.");
    t.get(&format!("{path}?start_date=2026-01-01&end_date=2026-06-01"), None)
        .await
        .assert_bad("Date range must not exceed 93 days.");
    t.get(&format!("{path}?start_date=2026-02-01&end_date=2026-01-01"), None)
        .await
        .assert_bad("start_date must be before or equal to end_date.");
    t.get(&format!("{path}?start_date=01-01-2026&end_date=2026-01-02"), None)
        .await
        .assert_bad("Invalid date format. Use YYYY-MM-DD.");
    // A refused token is 403/1000 like every route (W1-B11), before the window is read.
    for query in ["?month=jan", ""] {
        let res = t.get(&format!("{path}{query}"), Some("bad")).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
        assert_eq!(res.json["statusCode"], 1000);
    }
}

#[tokio::test]
async fn anonymous_visitors_get_global_events_only() {
    let Some(t) = TestApp::start().await else { return };
    let (year, month): (i64, i64) = sqlx::query_as(
        "SELECT CAST(YEAR(start_datetime) AS SIGNED), CAST(MONTH(start_datetime) AS SIGNED) FROM events
         WHERE deleted_at IS NULL AND scope = 'global' AND status IN ('published', 'ongoing', 'completed')
         GROUP BY 1, 2 ORDER BY COUNT(*) DESC, 1, 2 LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let names =
        ["jan", "february", "MAR", "april", "may", "June", "jul", "august", "sep", "october", "nov", "december"];
    let start = format!("{year:04}-{month:02}-01");
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let end = format!("{ny:04}-{nm:02}-01");
    let want = global_events(&t.pool, &start, &end).await;
    assert!(!empty(&want));
    let name = names[month as usize - 1];
    let res = t.get(&format!("dashboard/calendar/events/?month=%20{name}&year={year}"), None).await;
    let body = res.ok();
    assert_eq!(got(&body["events"]), want);
    assert!(empty(&got(&body["sessions"])));
    // The same days as a range, both ends included.
    let last: String =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT DATE_FORMAT(LAST_DAY('{start}'), '%Y-%m-%d')")))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let range = t.get(&format!("dashboard/calendar/events/?start_date={start}&end_date={last}"), None).await;
    assert_eq!(range.ok(), body);

    let only = |b: &str| {
        let mut w = want.clone();
        for k in BUCKETS.iter().filter(|k| **k != b) {
            w.get_mut(*k).unwrap().clear();
        }
        w
    };
    let completed = t.get(&format!("dashboard/calendar/events/?month={name}&year={year}&status=COMPLETED"), None).await;
    assert_eq!(got(&completed.ok()["events"]), only("completed"));
    let nothing = t.get(&format!("dashboard/calendar/events/?month={name}&year={year}&status=live"), None).await;
    assert!(empty(&got(&nothing.ok()["events"])));
}

/// A mentor of the given kind who leads sessions, with a 91-day window
/// (`start`, last day included) from their first session.
async fn mentor(pool: &MySqlPool, kind: &str) -> (Fixture, String, String) {
    let role = "EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                WHERE rl.user_id = u.id AND rl.verified = 1 AND rl.is_active = 1 AND r.title = 'Mentor')";
    let grant = "EXISTS (SELECT 1 FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
                 JOIN user_mentor m ON m.user_id = a.user_id
                 WHERE a.user_id = u.id AND a.status = 'APPROVED' AND m.is_active = 1 AND g.is_active = 1)";
    let neither = format!("NOT {role} AND NOT {grant}");
    let filter = match kind {
        "role" => format!("{role} AND NOT {grant}"),
        "grant" => format!("{grant} AND NOT {role}"),
        "unverified role" => format!(
            "{neither} AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                                   WHERE rl.user_id = u.id AND rl.verified = 0 AND r.title = 'Mentor')"
        ),
        "pending application" => format!(
            "{neither} AND EXISTS (SELECT 1 FROM mentor_scope_grant g
                                   JOIN mentor_application a ON a.id = g.application_id
                                   WHERE a.user_id = u.id AND a.status <> 'APPROVED' AND g.is_active = 1)"
        ),
        _ => neither,
    };
    sqlx::query_as::<_, (String, String, String, String)>(sqlx::AssertSqlSafe(format!(
        "SELECT u.id, u.muid, DATE_FORMAT(MIN(s.starts_at), '%Y-%m-%d'),
                DATE_FORMAT(DATE_ADD(MIN(s.starts_at), INTERVAL 90 DAY), '%Y-%m-%d')
         FROM `user` u JOIN mentorship_session_user_link l ON l.user_id = u.id AND l.participant_role = 'MENTOR'
         JOIN mentorship_session s ON s.id = l.session_id AND s.is_deleted = 0
         WHERE u.suspended_at IS NULL AND {filter}
         GROUP BY u.id, u.muid ORDER BY COUNT(*) DESC, u.id LIMIT 1"
    )))
    .fetch_one(pool)
    .await
    .map_or_else(|e| panic!("no {kind} mentor: {e}"), |(id, muid, start, last)| (Fixture { id, muid }, start, last))
}

#[tokio::test]
async fn mentors_see_the_sessions_they_lead() {
    let Some(t) = TestApp::start().await else { return };
    for kind in ["role", "grant"] {
        let (user, start, last) = mentor(&t.pool, kind).await;
        let end: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT DATE_FORMAT(DATE_ADD('{last}', INTERVAL 1 DAY), '%Y-%m-%d')"
        )))
        .fetch_one(&t.pool)
        .await
        .unwrap();
        let path = format!("dashboard/calendar/events/?start_date={start}&end_date={last}");
        let before = led_sessions(&t.pool, &user.id, &start, &end).await;
        let res = t.get(&path, Some(&token(&user))).await;
        let after = led_sessions(&t.pool, &user.id, &start, &end).await;
        let sessions = got(&res.ok()["sessions"]);
        assert!(sessions == before || sessions == after, "{kind}: {sessions:?} vs {before:?}");
        assert!(!empty(&sessions), "{kind}: the mentor leads sessions in the window");
        // Their own sessions show every meeting link.
        for b in BUCKETS {
            for s in res.ok()["sessions"][b].as_array().unwrap() {
                let link: Option<String> =
                    sqlx::query_scalar("SELECT meeting_link FROM mentorship_session WHERE id = ?")
                        .bind(s["id"].as_str().unwrap())
                        .fetch_one(&t.pool)
                        .await
                        .unwrap();
                assert_eq!(s["meeting_link"].as_str(), link.as_deref());
            }
        }
        // One bucket only.
        let completed = t.get(&format!("{path}&status=completed"), Some(&token(&user))).await;
        let only = got(&completed.ok()["sessions"]);
        assert!(only["upcoming"].is_empty() && only["ongoing"].is_empty());
        assert_eq!(only["completed"], sessions["completed"]);
    }
    // Leading sessions without being a mentor shows none.
    for kind in ["neither", "unverified role", "pending application"] {
        let (user, start, last) = mentor(&t.pool, kind).await;
        let path = format!("dashboard/calendar/events/?start_date={start}&end_date={last}");
        let res = t.get(&path, Some(&token(&user))).await;
        assert!(empty(&got(&res.ok()["sessions"])), "{kind}");
    }
}

#[tokio::test]
async fn members_see_their_scoped_events() {
    let Some(t) = TestApp::start().await else { return };
    // A member of a campus with listed campus events, and 91 days from the first of them.
    let (id, muid, start, last): (String, String, String, String) = sqlx::query_as(
        "SELECT u.id, u.muid, DATE_FORMAT(MIN(e.start_datetime), '%Y-%m-%d'),
                DATE_FORMAT(DATE_ADD(MIN(e.start_datetime), INTERVAL 90 DAY), '%Y-%m-%d')
         FROM events e JOIN user_organization_link l ON l.org_id = e.scope_org_id AND l.verified = 1
         JOIN `user` u ON u.id = l.user_id
         WHERE e.deleted_at IS NULL AND e.status IN ('published', 'ongoing', 'completed') AND e.scope = 'campus'
           AND u.suspended_at IS NULL
         GROUP BY u.id, u.muid ORDER BY u.id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let end = (NaiveDate::parse_from_str(&last, "%Y-%m-%d").unwrap() + chrono::Duration::days(1)).to_string();
    let path = format!("dashboard/calendar/events/?start_date={start}&end_date={last}");
    let user = Fixture { id: id.clone(), muid };
    let member = got(&t.get(&path, Some(&token(&user))).await.ok()["events"]);
    assert_eq!(member, seen_events(&t.pool, Some(&id), (&start, &end), 100).await);
    let anonymous = got(&t.get(&path, None).await.ok()["events"]);
    let count = |b: &Buckets| b.values().map(Vec::len).sum::<usize>();
    assert!(count(&member) > count(&anonymous), "the member also sees their campus events");
}

#[tokio::test]
async fn caps_apply_per_bucket() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let core = pending.core().await;
    // The seed fills no bucket to 100, so the same query runs with a cap of 2.
    let day = |y| NaiveDate::from_ymd_opt(y, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
    let window = (day(2000), day(2100));
    let span = ("2000-01-01", "2100-01-01");
    let all = seen_events(&core.pool, None, span, usize::MAX).await;
    assert!(all.values().all(|b| b.len() > 2), "every bucket holds more than the cap: {all:?}");
    let two = event_buckets(&core, &Viewer::Anonymous, &Bucket::ALL, window, 2).await.unwrap();
    assert_eq!(got(&serde_json::to_value(&two).unwrap()), seen_events(&core.pool, None, span, 2).await);
    let ongoing = event_buckets(&core, &Viewer::Anonymous, &[Bucket::Ongoing], window, 2).await.unwrap();
    let ongoing = got(&serde_json::to_value(&ongoing).unwrap());
    assert!(ongoing["upcoming"].is_empty() && ongoing["completed"].is_empty());
    assert_eq!(ongoing["ongoing"], all["ongoing"][..2]);

    // Sessions: the first of each bucket, in order.
    let (user, _, _) = mentor(&core.pool, "role").await;
    let filter = "s.id IN (SELECT ml.session_id FROM mentorship_session_user_link ml
                           WHERE ml.user_id = ? AND ml.participant_role = 'MENTOR') AND s.is_deleted = 0";
    let rows = sessions::load(&core.pool, filter, &[Arg::Str(user.id.clone())]).await.unwrap();
    let now = chrono::Utc::now().naive_utc();
    let full = got(&serde_json::to_value(sessions::bucketed(&rows, now, &Links::All, usize::MAX)).unwrap());
    let one = got(&serde_json::to_value(sessions::bucketed(&rows, now, &Links::All, 1)).unwrap());
    assert!(full.values().filter(|b| b.len() > 1).count() > 0, "a bucket holds more than one session");
    for b in BUCKETS {
        assert_eq!(one[b], full[b].iter().take(1).cloned().collect::<Vec<_>>(), "{b}");
    }
}

async fn run(pool: &MySqlPool, sql: &'static str, args: &[&str]) {
    let mut q = sqlx::query(sql);
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

#[tokio::test]
async fn mentor_check_needs_an_approved_application_an_active_profile_and_grant() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let core = pending.core().await;
    let pool = &core.pool;
    // A user with no mentor rows, no Mentor role link and no sessions, so no
    // other test can pick them while their rows change here.
    let user = pick(
        pool,
        "u.suspended_at IS NULL
         AND NOT EXISTS (SELECT 1 FROM mentor_application a WHERE a.user_id = u.id)
         AND NOT EXISTS (SELECT 1 FROM user_mentor m WHERE m.user_id = u.id)
         AND NOT EXISTS (SELECT 1 FROM mentorship_session_user_link ml WHERE ml.user_id = u.id)
         AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                         WHERE rl.user_id = u.id AND r.title = 'Mentor')",
        700,
    )
    .await;
    let u = user.id.as_str();
    let cleanup = || async {
        run(pool, "DELETE FROM mentor_scope_grant WHERE id = 'w1-calendar-grant'", &[]).await;
        run(pool, "DELETE FROM user_mentor WHERE id = 'w1-calendar-profile'", &[]).await;
        run(pool, "DELETE FROM mentor_application WHERE id = 'w1-calendar-application'", &[]).await;
    };
    cleanup().await;
    run(
        pool,
        "INSERT INTO mentor_application (id, user_id, mentor_tier, status, created_by_id, updated_by_id, created_at, updated_at)
         VALUES ('w1-calendar-application', ?, 'IG_MENTOR', 'APPROVED', ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        &[u, u, u],
    )
    .await;
    run(
        pool,
        "INSERT INTO user_mentor (id, user_id, updated_by, created_by, mentor_tier, status, is_active)
         VALUES ('w1-calendar-profile', ?, ?, ?, 'IG_MENTOR', 'APPROVED', 0)",
        &[u, u, u],
    )
    .await;
    run(
        pool,
        "INSERT INTO mentor_scope_grant (id, mentor_id, scope_type, is_active, granted_by, granted_at, application_id)
         VALUES ('w1-calendar-grant', 'w1-calendar-profile', 'IG_MENTOR', 1, ?, UTC_TIMESTAMP(), 'w1-calendar-application')",
        &[u],
    )
    .await;
    // Each step changes one row from the step before.
    let steps: [(&str, &'static str, bool); 4] = [
        ("inactive profile", "UPDATE user_mentor SET is_active = 0 WHERE id = 'w1-calendar-profile'", false),
        ("all active", "UPDATE user_mentor SET is_active = 1 WHERE id = 'w1-calendar-profile'", true),
        ("inactive grant", "UPDATE mentor_scope_grant SET is_active = 0 WHERE id = 'w1-calendar-grant'", false),
        (
            "pending application",
            "UPDATE mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
             SET g.is_active = 1, a.status = 'PENDING' WHERE g.id = 'w1-calendar-grant'",
            false,
        ),
    ];
    let mut seen = Vec::new();
    for (name, sql, want) in steps {
        run(pool, sql, &[]).await;
        seen.push((name, is_mentor(&core, u).await.unwrap(), want));
    }
    cleanup().await;
    for (name, got, want) in seen {
        assert_eq!(got, want, "{name}");
    }
}
