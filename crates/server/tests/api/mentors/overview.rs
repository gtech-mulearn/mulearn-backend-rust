//! `overview/`: one block per held scope, Django's keys (Q7): pending
//! reviews are KAL rows not yet appraised, company and campus learners are
//! verified links only (W4-MEN-19).

use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{M, Team, grant_row, ig, mentor};
use crate::common::{Fixture, TestApp, adding_accounts, settled};

/// A verified (or pending) membership of `org`.
async fn member(pool: &MySqlPool, user: &Fixture, org: &str, verified: bool) {
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
         VALUES (UUID(), ?, ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(org)
    .bind(verified)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// A wallet of `user` whose karma last moved `days` ago.
async fn wallet(pool: &MySqlPool, user: &Fixture, days: i64) {
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma_last_updated_at, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), ?, UTC_TIMESTAMP() - INTERVAL ? DAY, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(days)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// A submission of `user` on `task` (by default a seed task outside every
/// group and campus), appraised or not.
async fn submission(pool: &MySqlPool, user: &Fixture, task: Option<&str>, approved: Option<bool>) {
    let task: String = match task {
        Some(task) => task.to_owned(),
        None => {
            sqlx::query_scalar("SELECT id FROM task_list WHERE ig_id IS NULL AND org_id IS NULL ORDER BY id LIMIT 1")
                .fetch_one(pool)
                .await
                .unwrap()
        }
    };
    sqlx::query(
        "INSERT INTO karma_activity_log (id, user_id, task_id, appraiser_approved, updated_by, updated_at, created_by,
                                         created_at)
         VALUES (UUID(), ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(task)
    .bind(approved)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// An inactive task of organisation `org` (so no task count moves); its id.
async fn org_task(pool: &MySqlPool, by: &Fixture, org: &str, hashtag: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let kind: String =
        sqlx::query_scalar("SELECT id FROM task_type ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    sqlx::query(
        "INSERT INTO task_list (id, hashtag, title, karma, active, variable_karma, type_id, org_id, is_deleted,
                                created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, ?, 5, 0, 0, ?, ?, 0, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(hashtag)
    .bind(hashtag)
    .bind(kind)
    .bind(org)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A session of entity `id` and this type, `days` from now.
async fn session(pool: &MySqlPool, by: &Fixture, kind: &str, id: &str, status: &str, days: i64, deleted: bool) {
    sqlx::query(
        "INSERT INTO mentorship_session (id, title, starts_at, ends_at, status, is_deleted, session_type, entity_id,
                                         created_by, created_at, updated_by, updated_at)
         VALUES (UUID(), 'W4C', UTC_TIMESTAMP() + INTERVAL ? DAY, UTC_TIMESTAMP() + INTERVAL ? DAY + INTERVAL 1 HOUR, ?, ?, ?, ?, ?,
                 UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(days)
    .bind(days)
    .bind(status)
    .bind(deleted)
    .bind(kind)
    .bind(id)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn campus_and_company_scopes_count_verified_members_only() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "ovc", 4).await;
    let college = team.org(&t.pool, "College", "campus").await;
    let firm = team.org(&t.pool, "Company", "firm").await;
    let (app, _) = mentor(&t.pool, team.user(0), "CAMPUS_MENTOR", &college, Some(true)).await;
    grant_row(&t.pool, &app, "COMPANY_MENTOR", Some(&firm), team.user(0)).await;
    for (i, verified) in [(1, true), (2, true), (3, false)] {
        member(&t.pool, team.user(i), &college, verified).await;
    }
    member(&t.pool, team.user(1), &firm, true).await;
    member(&t.pool, team.user(3), &firm, false).await;
    wallet(&t.pool, team.user(1), 1).await;
    wallet(&t.pool, team.user(2), 60).await;
    // Two undecided and one decided submission of verified members: pending counts the undecided.
    submission(&t.pool, team.user(1), None, None).await;
    submission(&t.pool, team.user(1), None, None).await;
    submission(&t.pool, team.user(2), None, Some(true)).await;
    submission(&t.pool, team.user(3), None, None).await;
    // The firm's own task: one submission waits, one is appraised (by account 3, outside the campus count).
    let firm_task = org_task(&t.pool, team.user(0), &firm, &format!("#{}", team.mark)).await;
    submission(&t.pool, team.user(3), Some(&firm_task), None).await;
    submission(&t.pool, team.user(3), Some(&firm_task), Some(true)).await;
    let (circle_ig, _) = ig(&t.pool, 12).await;
    sqlx::query(
        "INSERT INTO learning_circle (id, title, description, ig_id, org_id, updated_at, created_by, created_at)
         VALUES (UUID(), 'W4C circle', 'Circle', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&circle_ig)
    .bind(&college)
    .bind(team.id(0))
    .execute(&t.pool)
    .await
    .unwrap();
    let m = team.user(0);
    session(&t.pool, m, "CAMPUS_SESSION", &college, "SCHEDULED", 1, false).await;
    session(&t.pool, m, "CAMPUS_SESSION", &college, "CANCELLED", 2, false).await;
    session(&t.pool, m, "CAMPUS_SESSION", &college, "COMPLETED", -1, false).await;
    session(&t.pool, m, "CAMPUS_SESSION", &college, "COMPLETED", -1, true).await;
    session(&t.pool, m, "COMPANY_SESSION", &firm, "COMPLETED", -3, false).await;
    let res = t.get(&format!("{M}/overview/"), Some(team.tok(0))).await;
    assert_eq!(res.general(), Some("Mentor dashboard fetched successfully."), "{}", res.json);
    let mut scopes = vec![
        json!({"scope_type": "CAMPUS_MENTOR", "scope_id": college, "scope_name": format!("{} campus", team.mark),
               "metrics": {"total_learners": 2, "active_learners": 1, "inactive_learners": 1, "upcoming_sessions": 1,
                           "completed_sessions": 1, "campus_learning_circles": 1, "pending_task_reviews": 2,
                           "campus_tasks": 0}}),
        json!({"scope_type": "COMPANY_MENTOR", "scope_id": firm, "scope_name": format!("{} firm", team.mark),
               "metrics": {"total_assigned_learners": 1, "active_learners": 1, "inactive_learners": 0, "gigs_tasks": 0,
                           "pending_appraisals": 1, "completed_appraisals": 1, "upcoming_sessions": 0,
                           "completed_sessions": 1, "open_opportunities": 0}}),
    ];
    scopes.sort_by_key(|s| (s["scope_type"].as_str().unwrap().to_owned(), s["scope_id"].as_str().unwrap().to_owned()));
    assert_eq!(res.ok(), &json!({"scopes": scopes}));
    sqlx::query("DELETE FROM learning_circle WHERE org_id = ?").bind(&college).execute(&t.pool).await.unwrap();
    sqlx::query("DELETE FROM karma_activity_log WHERE task_id = ?").bind(&firm_task).execute(&t.pool).await.unwrap();
    sqlx::query("DELETE FROM task_list WHERE id = ?").bind(&firm_task).execute(&t.pool).await.unwrap();
    team.drop(&t.pool).await;
}

/// The IG block computed apart from the route.
async fn ig_metrics(pool: &MySqlPool, ig: &str) -> Value {
    let count = |sql: &'static str| async move {
        let n: i64 = sqlx::query_scalar(sql).bind(ig).fetch_one(pool).await.unwrap();
        n
    };
    let total =
        count("SELECT COUNT(*) FROM user_ig_link WHERE ig_id = ? AND assignment_type = 'LEARNER' AND is_active = 1")
            .await;
    let active = count(
        "SELECT COUNT(*) FROM user_ig_link l WHERE l.ig_id = ? AND l.assignment_type = 'LEARNER' AND l.is_active = 1
           AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = l.user_id
                       AND w.karma_last_updated_at >= UTC_TIMESTAMP() - INTERVAL 30 DAY)",
    )
    .await;
    json!({
        "total_ig_learners": total,
        "active_ig_learners": active,
        "inactive_ig_learners": total - active,
        "upcoming_sessions": count("SELECT COUNT(*) FROM mentorship_session WHERE entity_id = ? AND session_type = 'IG_SESSION'
            AND starts_at > UTC_TIMESTAMP() AND is_deleted = 0 AND status NOT IN ('CANCELLED', 'REJECTED')").await,
        "completed_sessions": count("SELECT COUNT(*) FROM mentorship_session WHERE entity_id = ? AND session_type = 'IG_SESSION'
            AND status = 'COMPLETED' AND is_deleted = 0").await,
        "pending_tasks": count("SELECT COUNT(*) FROM karma_activity_log k WHERE k.appraiser_approved IS NULL
            AND k.task_id IN (SELECT id FROM task_list WHERE ig_id = ?)").await,
        "ig_learning_circles": count("SELECT COUNT(*) FROM learning_circle WHERE ig_id = ?").await,
        "open_opportunities": count("SELECT COUNT(*) FROM ig_opportunity WHERE ig_id = ? AND status = 'PUBLISHED'").await,
        "ig_tasks": count("SELECT COUNT(*) FROM task_list WHERE ig_id = ? AND active = 1").await,
    })
}

#[tokio::test]
async fn an_ig_scope_counts_the_groups_learners_sessions_and_tasks() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "ovi", 2).await;
    let (g, _) = ig(&t.pool, 12).await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &g, Some(true)).await;
    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, assignment_type, is_active, created_by, created_at)
         VALUES (UUID(), ?, ?, 'LEARNER', 1, ?, UTC_TIMESTAMP())",
    )
    .bind(team.id(1))
    .bind(&g)
    .bind(team.id(1))
    .execute(&t.pool)
    .await
    .unwrap();
    wallet(&t.pool, team.user(1), 0).await;
    session(&t.pool, team.user(0), "IG_SESSION", &g, "SCHEDULED", 1, false).await;
    let ((), got) = settled(
        || ig_metrics(&t.pool, &g),
        || async {
            // A fresh app: the overview cache is per process.
            let app = TestApp::start().await.unwrap();
            let res = app.get(&format!("{M}/overview/"), Some(team.tok(0))).await;
            let scopes = res.ok()["scopes"].as_array().unwrap().clone();
            assert_eq!(scopes.len(), 1, "{scopes:?}");
            assert_eq!(scopes[0]["scope_id"], json!(g));
            ((), scopes[0]["metrics"].clone())
        },
    )
    .await;
    assert!(got["total_ig_learners"].as_i64().unwrap() >= 1);
    assert!(got["upcoming_sessions"].as_i64().unwrap() >= 1);
    team.drop(&t.pool).await;
}
