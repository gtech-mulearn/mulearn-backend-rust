//! The review queue: who sees which tasks, the review checks in Django's
//! order, the written columns, the history row and the submitter's note.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{Staff, T, UNSTAFFED, cleanup, history, insert_task, mark_ig_lead};
use crate::common::{Fixture, pick, token};

const MARK: &str = "#w2-review-";
const NOTES: &str = "('Task Approved', 'Task Rejected', 'Task Changes Requested')";
/// Two company rows for one user: the table has no unique key on the user.
const COMPANIES: [&str; 2] = ["w2-review-co-1", "w2-review-co-2"];

/// Gives `user` two company profiles, named after their ids.
async fn companies(pool: &MySqlPool, user: &str) {
    for id in COMPANIES {
        sqlx::query("INSERT INTO company (id, company_user_id, name, description, slug) VALUES (?, ?, ?, 'test', ?)")
            .bind(id)
            .bind(user)
            .bind(id)
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }
}

/// Gives `user` a verified link to `role` (revoked when `revoked`).
async fn grant(pool: &MySqlPool, user: &str, role: &str, revoked: bool) {
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, revoked_at)
         SELECT UUID(), ?, r.id, 1, ?, UTC_TIMESTAMP(), 1, IF(?, UTC_TIMESTAMP(), NULL) FROM role r WHERE r.title = ?",
    )
    .bind(user)
    .bind(user)
    .bind(revoked)
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
}

/// Removes the rows this test adds besides its tasks.
async fn tidy(pool: &MySqlPool, users: &[&Fixture]) {
    for u in users {
        sqlx::query(
            "DELETE rl FROM user_role_link rl JOIN role r ON r.id = rl.role_id
             WHERE rl.user_id = ? AND r.title IN ('coder ClusterIGLead', 'Admins', 'Company')",
        )
        .bind(&u.id)
        .execute(pool)
        .await
        .unwrap();
        let sql = format!("DELETE FROM notification WHERE user_id = ? AND title IN {NOTES}");
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&u.id).execute(pool).await.unwrap();
    }
    sqlx::query("DELETE FROM company WHERE id IN (?, ?)")
        .bind(COMPANIES[0])
        .bind(COMPANIES[1])
        .execute(pool)
        .await
        .unwrap();
    cleanup(pool, MARK).await;
}

/// Sets `revoked_at` (`UTC_TIMESTAMP()` or `NULL`) on the user's Company link.
async fn revoke(pool: &MySqlPool, user: &str, at: &str) {
    let sql = format!(
        "UPDATE user_role_link rl JOIN role r ON r.id = rl.role_id SET rl.revoked_at = {at}
         WHERE rl.user_id = ? AND r.title = 'Company'"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(user).execute(pool).await.unwrap();
}

fn hashtags(res: &Value) -> Vec<&str> {
    res["response"]["tasks"].as_array().unwrap().iter().map(|t| t["hashtag"].as_str().unwrap()).collect()
}

/// Who sees what in `pending/`, and its filters.
async fn queue(s: &Staff, lead: &str, revoked: &str) {
    let q = |extra: &str| format!("{T}/pending/?search={}&{extra}", &MARK[1..]);
    let res = s.t.json("GET", &q(""), Some(&s.plain_token), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    let res = s.t.json("GET", &q(""), Some(revoked), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "a revoked Admin link reviews nothing (W2-TSK-23)");
    let res = s.t.json("GET", &q(""), Some(&s.admin_token), &json!({})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    assert_eq!(res.json["message"]["general"], json!(["Tasks fetched successfully."]));
    assert_eq!(hashtags(&res.json), [format!("{MARK}a"), format!("{MARK}b")], "oldest first, once each");
    let row = &res.json["response"]["tasks"][0];
    assert_eq!(row["company_name"], COMPANIES[0], "the requester's first company");
    let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "title",
            "hashtag",
            "description",
            "karma",
            "approval_status",
            "rejection_reason",
            "ig",
            "type",
            "company_name",
            "requested_by",
            "requested_at",
            "reviewed_by",
            "reviewed_at",
            "created_by",
            "created_at",
            "updated_by",
            "updated_at"
        ]
    );
    assert_eq!(row["ig"]["category"], "coder");
    assert_eq!(row["requested_by"]["id"], s.plain.id);
    let res = s.t.json("GET", &q(""), Some(lead), &json!({})).await;
    assert_eq!(hashtags(&res.json), [format!("{MARK}a")], "a cluster lead sees IG-lead tasks of the cluster");
    let res = s.t.json("GET", &q("source=ig_lead"), Some(&s.admin_token), &json!({})).await;
    assert_eq!(hashtags(&res.json), [format!("{MARK}a")]);
    let res = s.t.json("GET", &q("role=admin"), Some(&s.admin_token), &json!({})).await;
    assert_eq!(hashtags(&res.json), Vec::<&str>::new());
    let pool = &s.t.pool;
    crate::common::grant(pool, &s.plain, "Company", true, true).await;
    revoke(pool, &s.plain.id, "UTC_TIMESTAMP()").await;
    let res = s.t.json("GET", &q("source=company"), Some(&s.admin_token), &json!({})).await;
    assert_eq!(hashtags(&res.json), Vec::<&str>::new(), "a revoked Company link makes no company task");
    revoke(pool, &s.plain.id, "NULL").await;
    let res = s.t.json("GET", &q("source=company"), Some(&s.admin_token), &json!({})).await;
    assert_eq!(hashtags(&res.json), [format!("{MARK}b")], "IG-lead tasks are left out");
    let res = s.t.json("GET", &q("approval_status=nope"), Some(&s.admin_token), &json!({})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        res.json["message"]["general"],
        json!(["Invalid approval_status. Allowed: approved, changes_requested, pending, rejected."])
    );
}

/// The refusals, in Django's order.
async fn refusals(s: &Staff, lead: &str, ig_task: &str, other: &str, own: &str) {
    let review = |id: &str| format!("{T}/{id}/review/");
    let call = |id: &str, tok: &str, body: Value| {
        let path = review(id);
        let tok = tok.to_owned();
        async move { s.t.json("PATCH", &path, Some(&tok), &body).await }
    };
    let res = call(other, lead, json!({"action": "approve"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "not an IG-lead task: {}", res.json);
    let res = call(ig_task, lead, json!({"action": "nope"})).await;
    assert_eq!(res.json["message"]["error_code"], "INVALID_ACTION");
    let res = call(ig_task, lead, json!({"action": "approve", "usage_count": 2})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = call(ig_task, &s.admin_token, json!({"action": "reject", "bonus_karma": 2})).await;
    assert_eq!(
        res.json["message"]["general"],
        json!(["Task configuration overrides can only be applied when approving."])
    );
    let res = call(ig_task, lead, json!({"action": "reject", "reason": " "})).await;
    assert_eq!((res.status, &res.json["message"]["error_code"]), (StatusCode::BAD_REQUEST, &json!("REASON_REQUIRED")));
    let res =
        call(ig_task, lead, json!({"action": "reject", "reason": "x", "expected_updated_at": "2001-01-01T00:00:00Z"}))
            .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.json);
    assert_eq!(
        (res.json["statusCode"].clone(), &res.json["message"]["error_code"]),
        (json!(409), &json!("TASK_MODIFIED"))
    );
    let res = call("00000000-0000-4000-8000-000000000000", lead, json!({"action": "approve"})).await;
    assert_eq!(res.json["message"]["error_code"], "TASK_NOT_FOUND");
    let res = call(own, &s.admin_token, json!({"action": "approve"})).await;
    assert_eq!(res.json["message"]["general"], json!(["You cannot review your own submitted task."]));
}

#[tokio::test]
async fn reviewers_see_their_queue_and_decide_once() {
    let Some(s) = Staff::start(4).await else { return };
    let pool = &s.t.pool;
    let lead = pick(pool, UNSTAFFED, 5).await;
    let revoked = pick(pool, UNSTAFFED, 6).await;
    tidy(pool, &[&s.plain, &lead, &revoked]).await;
    grant(pool, &lead.id, "coder ClusterIGLead", false).await;
    grant(pool, &revoked.id, "Admins", true).await;
    let ig_task = insert_task(pool, &format!("{MARK}a"), &s.plain.id, &s.plain.id, "pending").await;
    mark_ig_lead(pool, &ig_task, &s.plain.id).await;
    let other = insert_task(pool, &format!("{MARK}b"), &s.plain.id, &s.plain.id, "pending").await;
    sqlx::query("UPDATE task_list SET created_at = created_at + INTERVAL 1 SECOND WHERE id = ?")
        .bind(&other)
        .execute(pool)
        .await
        .unwrap();
    companies(pool, &s.plain.id).await;
    let (lead_token, revoked_token) = (token(&lead), token(&revoked));
    queue(&s, &lead_token, &revoked_token).await;
    let own = insert_task(pool, &format!("{MARK}c"), &s.admin.id, &s.admin.id, "pending").await;
    refusals(&s, &lead_token, &ig_task, &other, &own).await;

    let res =
        s.t.json(
            "PATCH",
            &format!("{T}/{ig_task}/review/"),
            Some(&lead_token),
            &json!({"action": "reject", "reason": " dup "}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    assert_eq!(res.json["message"]["general"], json!(["Task rejected."]));
    let r = &res.json["response"];
    assert_eq!(
        (&r["task_id"], &r["approval_status"], &r["active"], &r["rejection_reason"], &r["reviewed_by"]),
        (&json!(ig_task), &json!("rejected"), &json!(false), &json!("dup"), &json!(lead.id))
    );
    assert!(r["reviewed_at"].as_str().unwrap().ends_with("+00:00"));
    let log = history(pool, &ig_task).await;
    assert_eq!(log["TASK_REVIEW"]["approval_status"], "rejected");
    let note: (String, Option<String>) =
        sqlx::query_as("SELECT description, url FROM notification WHERE user_id = ? AND title = 'Task Rejected'")
            .bind(&s.plain.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        note,
        ("Your task \"W2 submitted\" was rejected: dup".into(), Some(format!("/dashboard/ig/tasks/{ig_task}/")))
    );
    let res =
        s.t.json("PATCH", &format!("{T}/{ig_task}/review/"), Some(&lead_token), &json!({"action": "approve"})).await;
    assert_eq!(res.json["message"]["error_code"], "INVALID_STATUS_TRANSITION");

    let updated: String =
        sqlx::query_scalar("SELECT DATE_FORMAT(updated_at, '%Y-%m-%dT%H:%i:%s') FROM task_list WHERE id = ?")
            .bind(&other)
            .fetch_one(pool)
            .await
            .unwrap();
    let body = json!({"action": "approve", "usage_count": "3", "variable_karma": "true", "bonus_karma": null,
                      "expected_updated_at": format!("{updated}Z")});
    let res = s.t.json("PATCH", &format!("{T}/{other}/review/"), Some(&s.admin_token), &body).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    let row: (bool, String, Option<i32>, bool, Option<i32>) = sqlx::query_as(
        "SELECT active <> 0, approval_status, usage_count, variable_karma <> 0, bonus_karma FROM task_list WHERE id = ?",
    )
    .bind(&other)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(row, (true, "approved".into(), Some(3), true, Some(0)));
    let url: Option<String> =
        sqlx::query_scalar("SELECT url FROM notification WHERE user_id = ? AND title = 'Task Approved'")
            .bind(&s.plain.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(url, None, "not an IG-lead task: no link");
    tidy(pool, &[&s.plain, &lead, &revoked]).await;
}
