//! Public session calendars: the dashboard's bucket rule (ADR 0029), the
//! answer's fields, meeting links, the month and status filters, unknown
//! ids and the shared per-client limit.

use std::collections::{BTreeMap, BTreeSet};

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::Value;
use sqlx::MySqlPool;

use crate::common::{Fixture, Pending, TestApp, pick, request, token};
use crate::permissions::{grant, reset};

type Buckets = BTreeMap<String, Vec<String>>;

/// The three calendars: path segment, session type, how the id is found.
const KINDS: [(&str, &str, &str); 3] = [
    ("ig-mentor", "ig_session", "SELECT id FROM interest_group WHERE id = s.entity_id"),
    ("campus-mentor", "campus_session", "SELECT id FROM organization WHERE id = s.entity_id AND org_type = 'College'"),
    ("company", "company_session", "SELECT id FROM organization WHERE id = s.entity_id AND org_type = 'Company'"),
];

/// The shown sessions of one calendar by bucket, worked out in SQL.
async fn expected(pool: &MySqlPool, kind: &str, entity: &str, extra: &str) -> Buckets {
    let sql = format!(
        "SELECT CASE WHEN s.status = 'SCHEDULED' AND s.starts_at > UTC_TIMESTAMP() THEN 'upcoming'
                     WHEN s.status = 'SCHEDULED' THEN 'ongoing' ELSE 'completed' END, s.id
         FROM mentorship_session s
         WHERE s.session_type = '{kind}' AND s.entity_id = '{entity}' AND s.is_deleted = 0
           AND s.status IN ('SCHEDULED', 'COMPLETED', 'CANCELLED', 'REJECTED') {extra}
         ORDER BY s.starts_at, s.id"
    );
    let rows: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(pool).await.unwrap();
    let mut out: Buckets = ["upcoming", "ongoing", "completed"].iter().map(|b| ((*b).to_owned(), Vec::new())).collect();
    for (bucket, id) in rows {
        out.get_mut(&bucket).unwrap().push(id);
    }
    out
}

fn got(res: &Value) -> Buckets {
    ["upcoming", "ongoing", "completed"]
        .iter()
        .map(|b| {
            ((*b).to_owned(), res[b].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_owned()).collect())
        })
        .collect()
}

fn items(res: &Value) -> Vec<&Value> {
    ["upcoming", "ongoing", "completed"].iter().flat_map(|b| res[b].as_array().unwrap()).collect()
}

/// Calls the calendar and checks its buckets against SQL run just before
/// and just after (a session may start in between).
async fn check(t: &TestApp, path: &str, tok: Option<&str>, kind: &str, entity: &str, extra: &str) -> Value {
    let before = expected(&t.pool, kind, entity, extra).await;
    let res = t.get(path, tok).await;
    let body = res.ok().clone();
    let after = expected(&t.pool, kind, entity, extra).await;
    let got = got(&body);
    assert!(got == before || got == after, "{path}\n got {got:?}\nwant {before:?}");
    body
}

/// The busiest calendar of `kind` that also holds hidden and cancelled sessions.
async fn busy(pool: &MySqlPool, kind: &str, lookup: &str) -> String {
    let sql = format!(
        "SELECT s.entity_id FROM mentorship_session s WHERE s.session_type = '{kind}' AND s.is_deleted = 0
           AND EXISTS ({lookup})
         GROUP BY s.entity_id
         HAVING SUM(s.status IN ('REQUESTED', 'PENDING_APPROVAL')) > 0 AND SUM(s.status = 'CANCELLED') > 0
         ORDER BY COUNT(*) DESC, s.entity_id LIMIT 1"
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn sessions_follow_the_dashboard_rule() {
    let Some(t) = TestApp::start().await else { return };
    for (segment, kind, lookup) in KINDS {
        let entity = busy(&t.pool, kind, lookup).await;
        let path = format!("calendar/{segment}/{entity}/sessions/");
        let body = check(&t, &path, None, kind, &entity, "").await;
        let shown: usize = got(&body).values().map(Vec::len).sum();
        assert!(shown > 5, "{segment}: the seed has sessions to show");

        // Requests and pending sessions are never shown (W1-B8).
        let hidden: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM mentorship_session WHERE entity_id = '{entity}'
               AND status IN ('REQUESTED', 'PENDING_APPROVAL')"
        )))
        .fetch_all(&t.pool)
        .await
        .unwrap();
        assert!(!hidden.is_empty(), "{segment}: the seed has hidden sessions");
        let ids: BTreeSet<&str> = items(&body).iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert!(hidden.iter().all(|h| !ids.contains(h.as_str())), "{segment}: a hidden session leaked");

        // Fields, mentor name and mentee count, and no link for anonymous callers.
        let want: Vec<(String, String, String, String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT s.id, DATE_FORMAT(s.starts_at, '%Y-%m-%dT%H:%i:%sZ'), DATE_FORMAT(s.ends_at, '%Y-%m-%dT%H:%i:%sZ'),
                    COALESCE((SELECT u.full_name FROM mentorship_session_user_link l JOIN `user` u ON u.id = l.user_id
                              WHERE l.session_id = s.id AND l.participant_role = 'MENTOR' ORDER BY l.id LIMIT 1),
                             cu.full_name),
                    (SELECT COUNT(*) FROM mentorship_session_user_link l
                     WHERE l.session_id = s.id AND l.participant_role = 'MENTEE')
             FROM mentorship_session s JOIN `user` cu ON cu.id = s.created_by
             WHERE s.entity_id = '{entity}' AND s.is_deleted = 0"
        )))
        .fetch_all(&t.pool)
        .await
        .unwrap();
        let want: BTreeMap<String, _> = want.into_iter().map(|w| (w.0.clone(), w)).collect();
        for s in items(&body) {
            let keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(
                keys,
                [
                    "id",
                    "title",
                    "description",
                    "mode",
                    "starts_at",
                    "ends_at",
                    "status",
                    "meeting_link",
                    "venue",
                    "mentor_name",
                    "mentee_count"
                ]
            );
            let w = &want[s["id"].as_str().unwrap()];
            assert_eq!(
                (s["starts_at"].as_str().unwrap(), s["ends_at"].as_str().unwrap()),
                (w.1.as_str(), w.2.as_str())
            );
            assert_eq!(s["mentor_name"], w.3.as_str());
            assert_eq!(s["mentee_count"], w.4);
            assert_eq!(s["meeting_link"], Value::Null);
        }
        // A refused token on a public calendar is anonymous.
        assert_eq!(t.get(&path, Some("bad")).await.ok(), &body);
    }
}

/// Sessions of one calendar whose link `user` may see.
async fn visible_links(pool: &MySqlPool, entity: &str, user: &str) -> BTreeSet<String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT s.id FROM mentorship_session s WHERE s.entity_id = '{entity}' AND s.meeting_link IS NOT NULL
           AND s.is_deleted = 0 AND s.status IN ('SCHEDULED', 'COMPLETED', 'CANCELLED', 'REJECTED')
           AND (s.created_by = '{user}' OR s.requested_by = '{user}'
                OR EXISTS (SELECT 1 FROM mentorship_session_user_link l WHERE l.session_id = s.id AND l.user_id = '{user}'))"
    )))
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .collect()
}

fn linked(body: &Value) -> BTreeSet<String> {
    items(body).iter().filter(|s| !s["meeting_link"].is_null()).map(|s| s["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn meeting_links_follow_who_takes_part() {
    let Some(pending) = Pending::new(&[]).await else { return };
    // A second core on the same Redis: its role-version bump reaches the app's cache.
    let core = pending.core().await;
    let t = pending.start().await;
    // A mentee of a shown company session with a link, who is not an Admin.
    let (entity, id, muid): (String, String, String) = sqlx::query_as(
        "SELECT s.entity_id, u.id, u.muid FROM mentorship_session s
         JOIN mentorship_session_user_link l ON l.session_id = s.id AND l.participant_role = 'MENTEE'
         JOIN `user` u ON u.id = l.user_id
         WHERE s.session_type = 'company_session' AND s.is_deleted = 0 AND s.meeting_link IS NOT NULL
           AND s.status IN ('SCHEDULED', 'COMPLETED', 'CANCELLED', 'REJECTED') AND u.suspended_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                           WHERE rl.user_id = u.id AND r.title = 'Admins')
         ORDER BY s.entity_id, u.id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let path = format!("calendar/company/{entity}/sessions/");
    // The anonymous answer fills the cache first; links are decided per caller.
    assert!(linked(&check(&t, &path, None, "company_session", &entity, "").await).is_empty());
    let mentee_fixture = Fixture { id: id.clone(), muid };
    let mentee = check(&t, &path, Some(&token(&mentee_fixture)), "company_session", &entity, "").await;
    let want = visible_links(&t.pool, &entity, &id).await;
    assert!(!want.is_empty(), "the mentee sees at least one link");
    assert_eq!(linked(&mentee), want);
    for s in items(&mentee).iter().filter(|s| !s["meeting_link"].is_null()) {
        let link: String = sqlx::query_scalar("SELECT meeting_link FROM mentorship_session WHERE id = ?")
            .bind(s["id"].as_str().unwrap())
            .fetch_one(&t.pool)
            .await
            .unwrap();
        assert_eq!(s["meeting_link"], link.as_str());
    }

    // Admins links that are not verified, or not active, show nothing more.
    for (verified, active) in [(false, true), (true, false)] {
        grant(&t.pool, &mentee_fixture, "Admins", verified, active).await;
        core.permissions.invalidate(&id).await;
        let res = check(&t, &path, Some(&token(&mentee_fixture)), "company_session", &entity, "").await;
        reset(&t.pool, &mentee_fixture).await;
        core.permissions.invalidate(&id).await;
        assert_eq!(linked(&res), want, "Admins link verified={verified} active={active}");
    }

    // A verified Admin sees every link.
    let admin = pick(
        &t.pool,
        "u.suspended_at IS NULL AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
           WHERE rl.user_id = u.id AND rl.verified = 1 AND rl.is_active = 1 AND r.title = 'Admins')",
        0,
    )
    .await;
    let all = check(&t, &path, Some(&token(&admin)), "company_session", &entity, "").await;
    let with_link: BTreeSet<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM mentorship_session WHERE entity_id = '{entity}' AND is_deleted = 0 AND meeting_link IS NOT NULL
           AND status IN ('SCHEDULED', 'COMPLETED', 'CANCELLED', 'REJECTED')"
    )))
    .fetch_all(&t.pool)
    .await
    .unwrap()
    .into_iter()
    .collect();
    assert!(with_link.len() > want.len(), "the Admin sees links the mentee does not");
    assert_eq!(linked(&all), with_link);
    // And the cached rows never carry a link to the next anonymous caller.
    assert!(linked(t.get(&path, None).await.ok()).is_empty());
}

#[tokio::test]
async fn month_and_status_filters() {
    let Some(t) = TestApp::start().await else { return };
    let (_, kind, lookup) = KINDS[1];
    let entity = busy(&t.pool, kind, lookup).await;
    let base = format!("calendar/campus-mentor/{entity}/sessions/");
    let (year, month): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT CAST(YEAR(MIN(starts_at)) AS SIGNED), CAST(MONTH(MIN(starts_at)) AS SIGNED) FROM mentorship_session
         WHERE entity_id = '{entity}' AND is_deleted = 0 AND status = 'COMPLETED'"
    )))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let in_month = format!("AND DATE_FORMAT(s.starts_at, '%Y-%m') = '{year:04}-{month:02}'");
    let by_month = check(&t, &format!("{base}?month={year}-{month}"), None, kind, &entity, &in_month).await;
    assert!(!got(&by_month)["completed"].is_empty(), "the month holds a completed session");
    check(
        &t,
        &format!("{base}?month={year}-{month:02}&status=completed"),
        None,
        kind,
        &entity,
        &format!("{in_month} AND s.status = 'COMPLETED'"),
    )
    .await;
    // An empty month is no month; the status is upper-cased.
    let all = check(&t, &format!("{base}?month="), None, kind, &entity, "").await;
    let scheduled =
        check(&t, &format!("{base}?status=Scheduled"), None, kind, &entity, "AND s.status = 'SCHEDULED'").await;
    assert!(got(&scheduled)["completed"].is_empty() && !got(&all)["completed"].is_empty());
    for hidden in ["requested", "pending_approval", "nonsense"] {
        let res = t.get(&format!("{base}?status={hidden}"), None).await;
        assert!(items(res.ok()).is_empty(), "{hidden}");
    }
    // The id is trimmed for the filter too (W1-B10), and its case does not matter.
    assert_eq!(got(t.get(&format!("calendar/campus-mentor/%20{entity}%20/sessions/"), None).await.ok()), got(&all));
    let upper = entity.to_uppercase();
    assert_eq!(got(t.get(&format!("calendar/campus-mentor/{upper}/sessions/"), None).await.ok()), got(&all));

    // A malformed month is a 400 (W1-B9), after the lookup as in Django.
    for bad in ["2026-13", "December", "2026-1-1"] {
        t.get(&format!("{base}?month={bad}"), None).await.assert_bad("Invalid month provided.");
    }
    t.get("calendar/campus-mentor/nope/sessions/?month=bad", None).await.assert_bad("Campus not found");
}

#[tokio::test]
async fn unknown_calendars_are_400() {
    let Some(t) = TestApp::start().await else { return };
    t.get("calendar/ig-mentor/nope/sessions/", None).await.assert_bad("Interest Group not found");
    t.get("calendar/campus-mentor/nope/sessions/", None).await.assert_bad("Campus not found");
    t.get("calendar/company/nope/sessions/", None).await.assert_bad("Company org not found");
    // An organisation of the other type is not found either.
    let company = busy(&t.pool, KINDS[2].1, KINDS[2].2).await;
    t.get(&format!("calendar/campus-mentor/{company}/sessions/"), None).await.assert_bad("Campus not found");
}

#[tokio::test]
async fn public_calendars_share_one_limit_per_client() {
    let Some(t) = TestApp::start().await else { return };
    let call = |path: &'static str, ip: &'static str| {
        t.call(request("GET", path, None).header("x-forwarded-for", ip).body(Body::empty()).unwrap())
    };
    for i in 0..60 {
        let path = if i % 2 == 0 { "calendar/events/" } else { "calendar/ig-mentor/nope/sessions/" };
        assert_ne!(call(path, "203.0.113.40").await.status, StatusCode::TOO_MANY_REQUESTS, "call {i}");
    }
    let res = call("calendar/company/nope/events/", "203.0.113.40").await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers.contains_key("retry-after"));
    // Another client is not affected, nor is the dashboard calendar.
    assert_eq!(call("calendar/events/", "203.0.113.41").await.status, StatusCode::OK);
    let dash = call("dashboard/calendar/events/?month=jan", "203.0.113.40").await;
    assert_eq!(dash.status, StatusCode::OK);
}

#[tokio::test]
async fn creators_see_their_sessions_links() {
    let Some(t) = TestApp::start().await else { return };
    // A creator who is not a participant of their session, and not an Admin.
    let (kind, entity, id, muid): (String, String, String, String) = sqlx::query_as(
        "SELECT s.session_type, s.entity_id, u.id, u.muid FROM mentorship_session s JOIN `user` u ON u.id = s.created_by
         WHERE s.is_deleted = 0 AND s.meeting_link IS NOT NULL AND u.suspended_at IS NULL
           AND s.status IN ('SCHEDULED', 'COMPLETED', 'CANCELLED', 'REJECTED')
           AND NOT EXISTS (SELECT 1 FROM mentorship_session_user_link l WHERE l.session_id = s.id AND l.user_id = s.created_by)
           AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                           WHERE rl.user_id = u.id AND r.title = 'Admins')
         ORDER BY s.id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let segment = KINDS.iter().find(|k| k.1 == kind.to_lowercase()).unwrap().0;
    let path = format!("calendar/{segment}/{entity}/sessions/");
    let body = check(&t, &path, Some(&token(&Fixture { id: id.clone(), muid })), &kind, &entity, "").await;
    let want = visible_links(&t.pool, &entity, &id).await;
    assert!(!want.is_empty(), "the creator has a session with a link here");
    assert_eq!(linked(&body), want);
}
