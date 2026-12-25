//! Daily timesheets: submit with task updates, the duplicate and leave
//! refusals, reads, and edits (W4-INT-13, W4-INT-15, W4-INT-29).

use axum::http::StatusCode;
use serde_json::json;

use super::{Cast, I, start, task, today};

const TEXT: &str = "Worked on the login page and fixed the session bug.";

#[tokio::test]
async fn a_day_is_submitted_once_and_moves_its_tasks() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "tsa", 1).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    let doing = task(&t.pool, &cast, 0, Some(&team), "NOT_STARTED", false).await;
    let path = format!("{I}/timesheets/");
    let day = today().to_string();

    // Interns may not set statuses submit refuses (W4-INT-13).
    let bad = json!({"entry_date": day, "description": TEXT, "hours": "7.5", "task": [{"task_id": doing, "status": "OVERDUE"}]});
    let res = t.json("POST", &path, Some(cast.tok(0)), &bad).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.response()["task"][0]["status"][0], "\"OVERDUE\" is not a valid choice.");

    let body = json!({"entry_date": day, "description": TEXT, "hours": "7.5",
                      "task": [{"task_id": doing, "status": "IN_PROGRESS", "remark": "half"}]});
    let res = t.json("POST", &path, Some(cast.tok(0)), &body).await;
    assert_eq!(res.general(), Some("Timesheet submitted successfully."), "{}", res.json);
    let again = t.json("POST", &path, Some(cast.tok(0)), &body).await;
    assert_eq!((again.status.as_u16(), again.general()), (409, Some("Timesheet for this date already exists.")));

    let (status, by): (String, String) = sqlx::query_as("SELECT status, updated_by FROM intern_task WHERE id = ?")
        .bind(&doing)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!((status.as_str(), by.as_str()), ("IN_PROGRESS", cast.id(0)));
    let quest: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM intern_karma_activity_log WHERE user_id = ? AND source = 'DAILY_LOG' AND karma = 0",
    )
    .bind(cast.id(0))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(quest, 1);

    let mine = t.get(&format!("{I}/timesheets/today/"), Some(cast.tok(0))).await;
    let row = mine.ok().clone();
    assert_eq!(
        (row["entry_date"].clone(), row["hours"].clone(), row["is_current_team"].clone()),
        (json!(day), json!("7.50"), json!(true))
    );
    assert_eq!(
        row["task"],
        json!([{"task_id": doing, "title": format!("{} task {}", cast.mark, &doing[..4]),
                                      "status": "IN_PROGRESS", "remark": "half"}])
    );
    assert_eq!(row["team"]["id"], json!(team));
    let list = t.get(&format!("{I}/timesheets/history/?scope=all"), Some(cast.tok(0))).await;
    assert_eq!(list.ok()["data"][0]["id"], row["id"]);
    t.get(&format!("{I}/timesheets/?scope=later"), Some(cast.tok(0)))
        .await
        .assert_bad("scope must be current, previous or all.");
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn edits_need_a_reason_and_a_null_task_list_resets_tasks() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "tsb", 2).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    let doing = task(&t.pool, &cast, 0, Some(&team), "NOT_STARTED", false).await;
    let body = json!({"entry_date": today().to_string(), "description": TEXT, "hours": 6,
                      "task": [{"task_id": doing, "status": "ON_HOLD"}]});
    t.json("POST", &format!("{I}/timesheets/"), Some(cast.tok(0)), &body).await.ok();
    let id: String = sqlx::query_scalar("SELECT id FROM intern_daily_timesheet WHERE user_id = ?")
        .bind(cast.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let path = format!("{I}/timesheets/{id}/");

    let res = t.json("PATCH", &path, Some(cast.tok(0)), &json!({"hours": 5})).await;
    assert_eq!(res.response(), &json!({"edit_reason": ["edit_reason is mandatory for all modifications."]}));
    let res =
        t.json("PATCH", &path, Some(cast.tok(0)), &json!({"entry_date": "2020-01-01", "edit_reason": "typo"})).await;
    assert_eq!(res.response(), &json!({"entry_date": ["entry_date cannot be changed."]}));
    // Django raised a TypeError on a null list (W4-INT-29): the task goes back.
    let res = t.json("PATCH", &path, Some(cast.tok(0)), &json!({"task": null, "edit_reason": "not this one"})).await;
    assert_eq!(res.general(), Some("Timesheet updated successfully."), "{}", res.json);
    let status: String = sqlx::query_scalar("SELECT status FROM intern_task WHERE id = ?")
        .bind(&doing)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(status, "NOT_STARTED");
    let audit: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM system_action_log WHERE entity_id = ? AND action_type = 'INTERN_TIMESHEET_EDIT' AND remarks = 'not this one'",
    )
    .bind(&id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(audit, 1);
    // Another person's timesheet is not found.
    cast.join(&t.pool, &core, 1, &team, false).await;
    t.json("PATCH", &path, Some(cast.tok(1)), &json!({"hours": 2, "edit_reason": "x"}))
        .await
        .assert_bad("Timesheet not found.");
    t.get(&path, Some(cast.tok(1))).await.assert_bad("Timesheet not found.");
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn approved_leave_blocks_the_day_but_not_former_members_reads() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "tsc", 2).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    cast.status(&t.pool, 0, "ON_LEAVE").await;
    let body = json!({"entry_date": today().to_string(), "description": TEXT, "hours": 6});
    t.json("POST", &format!("{I}/timesheets/"), Some(cast.tok(0)), &body)
        .await
        .assert_bad("You are currently on approved leave and cannot submit a timesheet.");
    let prefill = t.get(&format!("{I}/timesheets/prefill/"), Some(cast.tok(0))).await;
    assert_eq!(prefill.ok(), &json!({"tasks": [], "on_leave": true}));
    // An Intern role without a membership row: no team, nothing to submit.
    crate::common::grant(&t.pool, &cast.users[1], "Intern", true, true).await;
    t.json("POST", &format!("{I}/timesheets/"), Some(cast.tok(1)), &body).await.assert_bad("Not an active intern.");
    t.get(&format!("{I}/timesheets/today/"), Some(cast.tok(1))).await.assert_bad("No timesheet submitted for today.");
    cast.finish(&t.pool).await;
}
