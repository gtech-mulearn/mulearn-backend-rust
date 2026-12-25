//! Task proposals: a mentor proposes tasks for the groups of their IG
//! grants only; a proposal waits for review, an edit sends it back, and only
//! a pending one may be deleted (soft, audited).

use serde_json::json;

use super::kit::{cell, ids};
use super::{M, Team, actions, mentor};
use crate::common::{TestApp, adding_accounts};
use crate::companies::{coded, done, fields};

#[tokio::test]
async fn a_mentor_proposes_tasks_for_their_groups() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "pro", 2).await;
    let ((ig, _), (other, _)) = (super::ig(&t.pool, 8).await, super::ig(&t.pool, 9).await);
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(1), "IG_MENTOR", &other, Some(true)).await;
    let kind: String = sqlx::query_scalar("SELECT id FROM task_type WHERE title = 'General' LIMIT 1")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let tok = Some(team.tok(0));
    let res = t.get(&format!("{M}/tasks/ig-dropdown/"), tok).await;
    let groups: Vec<&str> = res.ok().as_array().unwrap().iter().map(|g| g["id"].as_str().unwrap()).collect();
    assert_eq!(groups, [ig.as_str()]);
    let tag = format!("#{}", team.mark);
    let body = |group: &str| json!({"hashtag": tag, "title": "Ship a demo", "karma": 25, "description": "Record it", "type": kind, "ig": group});
    let path = format!("{M}/tasks/");
    let res = t.json("POST", &path, tok, &body(&other)).await;
    fields(&res, json!({"ig": ["You are not assigned as a mentor for this Interest Group."]}));
    let mut odd = body(&ig);
    odd["approval_status"] = json!("approved");
    fields(&t.json("POST", &path, tok, &odd).await, json!({"approval_status": ["Unknown field."]}));
    done(&t.json("POST", &path, tok, &body(&ig)).await, "Task submitted for approval.");
    let id: String =
        sqlx::query_scalar("SELECT id FROM task_list WHERE hashtag = ?").bind(&tag).fetch_one(&t.pool).await.unwrap();
    for (column, want) in [("approval_status", "pending"), ("active", "0"), ("requested_by", team.id(0))] {
        assert_eq!(cell(&t.pool, "task_list", column, &id).await.as_deref(), Some(want), "{column}");
    }
    let res = t.json("POST", &path, tok, &body(&ig)).await;
    assert!(res.json["message"]["hashtag"].is_array(), "{}", res.json);
    // The caller's proposals only.
    assert_eq!(ids(t.get(&format!("{path}?search={}", team.mark), tok).await.ok()), [id.as_str()]);
    let one = format!("{path}{id}/");
    assert_eq!(t.get(&one, tok).await.ok()["id"], id.as_str());
    coded(&t.get(&one, Some(team.tok(1))).await, 404, "Task not found.");
    coded(&t.json("PUT", &one, Some(team.tok(1)), &json!({"title": "x"})).await, 404, "Task not found.");
    // An edit is strict and goes back to review.
    sqlx::query("UPDATE task_list SET approval_status = 'rejected' WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    fields(
        &t.json("PUT", &one, tok, &json!({"created_by": team.id(1)})).await,
        json!({"created_by": ["Unknown field."]}),
    );
    done(
        &t.json("PUT", &one, tok, &json!({"title": "Ship two demos"})).await,
        "Task updated and re-submitted for approval.",
    );
    assert_eq!(cell(&t.pool, "task_list", "title", &id).await.as_deref(), Some("Ship two demos"));
    assert_eq!(cell(&t.pool, "task_list", "approval_status", &id).await.as_deref(), Some("pending"));
    // Only a pending proposal may go.
    sqlx::query("UPDATE task_list SET approval_status = 'approved' WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    t.json("DELETE", &one, tok, &json!({}))
        .await
        .assert_bad("Cannot delete a task with status 'approved'. Only pending tasks can be deleted.");
    sqlx::query("UPDATE task_list SET approval_status = 'pending' WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    done(&t.json("DELETE", &one, tok, &json!({})).await, "Task deleted successfully.");
    assert_eq!(cell(&t.pool, "task_list", "is_deleted", &id).await.as_deref(), Some("1"));
    let logged = actions(&t.pool, team.id(0)).await;
    assert_eq!(logged, [("TASK_DELETE".to_owned(), id.clone(), Some("Task soft-deleted by Mentor".to_owned()))]);
    coded(&t.get(&one, tok).await, 404, "Task not found.");
    team.drop(&t.pool).await;
}
