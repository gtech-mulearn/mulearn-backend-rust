//! Event tasks (`manage/{id}/tasks/…`, served by the tasks crate) and the
//! task feed (`tasks/`): a manager's tasks wait for review, a reviewed
//! change sends them back, and a task with karma logs is not deleted.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{E, Suite, cleanup, event, link, lone_campus, one};

const MARK: &str = "rs-w4-tasks-";

/// The `(id, label)` rows `sql` selects, as `{id, key: label}` objects.
async fn named(pool: &MySqlPool, sql: &str, key: &str) -> Value {
    let rows: Vec<(String, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned())).fetch_all(pool).await.unwrap();
    rows.into_iter().map(|(id, v)| json!({"id": id, key: v})).collect()
}

/// The ids a paged list returned.
fn listed(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect()
}

/// The audit actions about a task, sorted by their text.
async fn task_audits(pool: &MySqlPool, task: &str) -> Vec<String> {
    let mut actions: Vec<String> = sqlx::query_scalar(
        "SELECT CAST(action_type AS CHAR) FROM system_action_log WHERE entity_name = 'task_list' AND entity_id = ?",
    )
    .bind(task)
    .fetch_all(pool)
    .await
    .unwrap();
    actions.sort();
    actions
}

/// A karma log of `user` for `task` (no karma, not approved).
async fn karma_log(pool: &MySqlPool, user: &str, task: &str) {
    sqlx::query(
        "INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, updated_by, updated_at,
                                         created_by, created_at)
         VALUES (UUID(), ?, 0, ?, 0, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(user)
    .bind(task)
    .bind(user)
    .bind(user)
    .execute(pool)
    .await
    .unwrap();
}

/// The pickers' lists as the tables hold them now.
async fn pickers(pool: &MySqlPool) -> Value {
    json!({
        "task_types": named(pool, "SELECT id, title FROM task_type ORDER BY title, id", "title").await,
        "interest_groups": named(pool, "SELECT id, name FROM interest_group ORDER BY name, id", "name").await,
        "levels": named(pool, "SELECT id, name FROM level ORDER BY name, id", "name").await,
        "channels": named(pool, "SELECT id, name FROM channel ORDER BY name, id", "name").await,
        "organizations": named(pool, "SELECT id, title FROM organization ORDER BY title, id", "title").await,
    })
}

/// `meta/`: the pickers' lists, managers only. Other suites write those
/// tables meanwhile, so the answer is compared when the tables read the
/// same before and after it (five tries).
async fn meta_lists(s: &Suite, base: &str, otok: &str, btok: &str) {
    let pool = &s.t.pool;
    s.t.get(&format!("{base}meta/"), Some(btok))
        .await
        .assert_bad("You do not have permission to manage tasks for this event.");
    for attempt in 1..=5 {
        let before = pickers(pool).await;
        let meta = s.t.get(&format!("{base}meta/"), Some(otok)).await;
        let after = pickers(pool).await;
        if before == after || attempt == 5 {
            assert_eq!(meta.general(), Some("Task metadata retrieved."));
            assert_eq!(meta.ok(), &after);
            return;
        }
    }
}

#[tokio::test]
async fn managers_keep_event_tasks_under_review() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let (owner, otok) = s.user(70).await;
    let (bare, btok) = s.user(71).await;
    let (member, mtok) = s.user(72).await;
    let (school, _, _) = lone_campus(pool, 2).await;
    link(pool, &member, &school).await;
    let set = [("status", "published"), ("scope", "campus"), ("scope_org_id", school.as_str())];
    let ev = event(pool, MARK, "Sprint", &owner, &set).await;
    let (type_id, type_title): (String, String) =
        sqlx::query_as("SELECT id, title FROM task_type ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let base = format!("{E}/manage/{ev}/tasks/");

    s.t.get(&base, Some(&btok)).await.assert_bad("You do not have permission to manage tasks for this event.");
    s.t.get(&format!("{E}/manage/{}/tasks/", uuid::Uuid::new_v4()), Some(&otok)).await.assert_bad("Event not found.");
    let empty = s.t.get(&base, Some(&otok)).await;
    assert_eq!(listed(empty.ok()), Vec::<String>::new());

    meta_lists(&s, &base, &otok, &btok).await;

    let hashtag = "#rsw4evtask";
    let post = |tok: String, body: Value| {
        let (app, base) = (&s.t, base.clone());
        async move { app.json("POST", &base, Some(&tok), &body).await }
    };
    let body = json!({"hashtag": hashtag, "title": format!("{MARK}Build"), "karma": 50, "type": type_id});
    post(btok.clone(), body.clone()).await.assert_bad("You do not have permission to manage tasks for this event.");
    let missing = post(otok.clone(), json!({"hashtag": hashtag})).await;
    assert_eq!(missing.status.as_u16(), 400);
    assert_eq!(
        (&missing.json["message"]["title"], &missing.json["message"]["type"]),
        (&json!(["This field is required."]), &json!(["This field is required."]))
    );
    let zero = post(otok.clone(), json!({"hashtag": hashtag, "title": "t", "karma": 0, "type": type_id})).await;
    assert_eq!(zero.status.as_u16(), 400, "{}", zero.json);
    assert!(zero.json["message"]["karma"].is_array());

    let res = post(otok.clone(), body.clone()).await;
    assert_eq!(res.general(), Some("Task created and linked to event. Pending admin approval."));
    let task = res.ok().clone();
    let id = task["id"].as_str().unwrap().to_owned();
    assert_eq!(
        (&task["hashtag"], &task["karma"], &task["approval_status"], &task["active"], &task["usage_count"]),
        (&json!(hashtag), &json!(50), &json!("pending"), &json!(false), &json!(1))
    );
    assert_eq!(task["type"], json!({"id": type_id, "title": type_title}));
    assert_eq!((&task["created_by"]["id"], &task["variable_karma"]), (&json!(owner.id), &json!(false)));
    let taken = post(otok.clone(), body.clone()).await;
    assert_eq!(taken.json["message"]["hashtag"], json!(["A task with this hashtag already exists."]));
    assert_eq!(task_audits(pool, &id).await, ["TASK_CREATE"]);
    assert_eq!(listed(s.t.get(&base, Some(&otok)).await.ok()), std::slice::from_ref(&id));

    let at = format!("{base}{id}/");
    s.t.get(&at, Some(&btok)).await.assert_bad("You do not have permission to manage tasks for this event.");
    s.t.get(&format!("{base}{}/", uuid::Uuid::new_v4()), Some(&otok))
        .await
        .assert_bad("Task not found or does not belong to this event.");
    let seen = s.t.get(&at, Some(&otok)).await;
    assert_eq!((seen.ok(), seen.general()), (&task, Some("Task detail retrieved.")));

    // The feed shows reviewed, live tasks of the events the caller sees.
    let feed = format!("{E}/tasks/?search=rsw4evtask");
    assert_eq!(listed(s.t.get(&feed, Some(&mtok)).await.ok()), Vec::<String>::new(), "a pending task is hidden");
    sqlx::query(
        "UPDATE task_list SET approval_status = 'approved', active = 1, reviewed_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(&id)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(listed(s.t.get(&feed, Some(&mtok)).await.ok()), std::slice::from_ref(&id));
    assert_eq!(listed(s.t.get(&feed, Some(&btok)).await.ok()), Vec::<String>::new(), "not at the campus");
    let anon = s.t.get(&feed, None).await;
    assert_eq!(anon.status.as_u16(), 403);
    let first = &s.t.get(&feed, Some(&mtok)).await.ok()["data"][0].clone();
    assert_eq!(first["completed"], false);

    // A title edit keeps the review; a karma edit sends it back.
    let res = s.t.json("PATCH", &at, Some(&otok), &json!({"title": format!("{MARK}Ship")})).await;
    assert_eq!(res.general(), Some("Task updated successfully."));
    assert_eq!((&res.ok()["approval_status"], &res.ok()["active"]), (&json!("approved"), &json!(true)));
    let res = s.t.json("PATCH", &at, Some(&otok), &json!({"karma": 60})).await;
    assert_eq!(
        (&res.ok()["karma"], &res.ok()["approval_status"], &res.ok()["active"]),
        (&json!(60), &json!("pending"), &json!(false))
    );
    let reviewed =
        one(pool, "SELECT CONCAT(IFNULL(reviewed_at, 'none'), '') FROM task_list WHERE id = ?", &[&id]).await;
    assert_eq!(reviewed, "none");
    assert_eq!(task_audits(pool, &id).await, ["TASK_CREATE", "TASK_UPDATE", "TASK_UPDATE"]);

    // A task with karma logs stays; then a soft delete.
    karma_log(pool, &member.id, &id).await;
    s.t.json("DELETE", &at, Some(&otok), &json!({}))
        .await
        .assert_bad("This task is in use (karma logs: 1) and cannot be deleted.");
    sqlx::query("DELETE FROM karma_activity_log WHERE task_id = ?").bind(&id).execute(pool).await.unwrap();
    s.t.json("DELETE", &at, Some(&btok), &json!({}))
        .await
        .assert_bad("You do not have permission to manage tasks for this event.");
    let gone = s.t.json("DELETE", &at, Some(&otok), &json!({})).await;
    assert_eq!((gone.ok(), gone.general()), (&json!({}), Some("Task deleted successfully.")));
    let deleted = one(pool, "SELECT CAST(is_deleted AS CHAR) FROM task_list WHERE id = ?", &[&id]).await;
    assert_eq!(deleted, "1", "the row stays, marked deleted");
    s.t.get(&at, Some(&otok)).await.assert_bad("Task not found or does not belong to this event.");
    assert_eq!(listed(s.t.get(&base, Some(&otok)).await.ok()), Vec::<String>::new());
    assert_eq!(task_audits(pool, &id).await, ["TASK_CREATE", "TASK_DELETE", "TASK_UPDATE", "TASK_UPDATE"]);

    cleanup(pool, MARK).await;
    s.take_all(&[&owner, &bare, &member]).await;
}
