//! `manage-interns/` tasks, leave, reviews and the missing reports.

use chrono::{Datelike, Duration};
use serde_json::{Value, json};

use super::{Cast, I, MI, start, task, today};
use crate::common::{TestApp, token};

const TEXT: &str = "Worked on the login page and fixed the session bug.";

/// The muid of account `id`.
async fn muid(pool: &sqlx::MySqlPool, id: &str) -> String {
    sqlx::query_scalar("SELECT muid FROM `user` WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
}

/// The values of `key` in a page.
fn column(v: &Value, key: &str) -> Vec<String> {
    v["data"].as_array().unwrap().iter().map(|r| r[key].as_str().unwrap_or_default().to_owned()).collect()
}

/// `PATCH` or `POST` as `tok`.
async fn send(t: &TestApp, method: &str, tok: &str, path: &str, body: Value) -> crate::common::Res {
    t.json(method, &format!("{MI}/{path}"), Some(tok), &body).await
}

#[tokio::test]
async fn a_task_is_made_edited_verified_reverted_and_deleted() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mwt", 3).await;
    let (a, b) = (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await);
    cast.join(&t.pool, &core, 0, &a, true).await;
    cast.join(&t.pool, &core, 1, &a, false).await;
    cast.join(&t.pool, &core, 2, &b, false).await;
    let (lead, admin) = (cast.tok(0).to_owned(), token(&cast.admin));
    let code: String =
        sqlx::query_scalar("SELECT code FROM intern_teams WHERE id = ?").bind(&a).fetch_one(&t.pool).await.unwrap();
    let hashtag = format!("#intern-{}-login-page", code.to_lowercase());
    let (m1, m2) = (muid(&t.pool, cast.id(1)).await, muid(&t.pool, cast.id(2)).await);
    let title = format!("{} login", cast.mark);
    let task_body = |who: &str, extra: Value| {
        let mut b = json!({"title": title, "description": "Build it.", "category": "DEV", "assigned_to": who,
                           "deadline": (today() + Duration::days(3)).to_string(), "hashtag": hashtag});
        b.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        b
    };
    let refused = |res: crate::common::Res| res.response().clone();
    let res = send(&t, "POST", &lead, "tasks/", task_body(&m2, json!({}))).await;
    assert_eq!(refused(res), json!({"assigned_to": ["You can only assign tasks to members of your own team."]}));
    let res = send(&t, "POST", &lead, "tasks/", task_body("nobody", json!({}))).await;
    assert_eq!(refused(res), json!({"assigned_to": ["User with muid or user_id 'nobody' does not exist."]}));
    let res = send(&t, "POST", &lead, "tasks/", task_body(&m1, json!({"hashtag": "#nope"}))).await;
    assert!(refused(res)["hashtag"][0].as_str().unwrap().starts_with("Hashtag must start with '#intern-"));
    let res = send(&t, "POST", &lead, "tasks/", task_body(&m1, json!({"deadline": "2001-01-01"}))).await;
    assert_eq!(refused(res), json!({"deadline": ["Task deadline cannot be in the past."]}));
    let res = send(&t, "POST", &lead, "tasks/", task_body(&m1, json!({"is_verified": true}))).await;
    assert_eq!(
        refused(res),
        json!({"non_field_errors": ["Task verification must be done via the dedicated verification endpoint."]})
    );
    let res = send(&t, "POST", &lead, "tasks/", task_body(&m1, json!({"x": 1}))).await;
    assert_eq!(refused(res), json!({"x": ["Unknown field."]}));
    let res = send(&t, "POST", &lead, "tasks/", task_body(&m1, json!({}))).await;
    assert_eq!(res.general(), Some("Task created successfully."));
    let id: String = sqlx::query_scalar("SELECT id FROM intern_task WHERE assigned_to = ?")
        .bind(cast.id(1))
        .fetch_one(&t.pool)
        .await
        .unwrap();

    let res = t.get(&format!("{MI}/tasks/?search={}", cast.mark), Some(&lead)).await;
    assert_eq!(column(res.ok(), "id"), std::slice::from_ref(&id));
    let res = t.get(&format!("{MI}/tasks/?team_id={b}&search={}", cast.mark), Some(&admin)).await;
    assert_eq!(column(res.ok(), "id"), Vec::<String>::new());
    let res = t.get(&format!("{MI}/tasks/{id}/"), Some(&lead)).await;
    assert_eq!((res.ok()["title"].as_str(), res.ok()["status"].as_str()), (Some(title.as_str()), Some("NOT_STARTED")));
    assert_eq!(res.ok()["assigned_to_muid"], m1);
    let res = t.get(&format!("{MI}/tasks/by-intern/{m1}/"), Some(&lead)).await;
    assert!(res.ok().to_string().contains(&id), "{}", res.json);
    t.get(&format!("{MI}/tasks/by-intern/nobody/"), Some(&lead)).await.assert_bad("User with muid 'nobody' not found.");

    let res =
        send(&t, "PATCH", &lead, &format!("tasks/{id}/"), json!({"status": "COMPLETED", "remark": "Done."})).await;
    assert_eq!(res.general(), Some("Task updated successfully."));
    let logged: Vec<(String, String)> = sqlx::query_as(
        "SELECT action_type, CAST(new_data AS CHAR) FROM system_action_log WHERE entity_id = ? ORDER BY created_at",
    )
    .bind(&id)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(logged[0].0, "INTERN_TASK_UPDATE");
    assert_eq!(serde_json::from_str::<Value>(&logged[0].1).unwrap(), json!({"status": "COMPLETED"}));

    verify_revert_and_delete(&t, &cast, (&a, &id), &hashtag).await;
    cast.finish(&t.pool).await;
}

/// The verification steps of [`a_task_is_made_edited_verified_reverted_and_deleted`]
/// on task `id` of `team`, made by Lead 0.
async fn verify_revert_and_delete(t: &TestApp, cast: &Cast, (team, id): (&str, &str), hashtag: &str) {
    let lead = cast.tok(0).to_owned();
    let mine = task(&t.pool, cast, 0, Some(team), "COMPLETED", false).await;
    let verify = |task: &str, karma: Value| {
        let (lead, path) = (lead.clone(), format!("tasks/{task}/verify/"));
        async move { send(t, "POST", &lead, &path, json!({"karma_awarded": karma})).await }
    };
    verify(&mine, json!(5)).await.assert_bad("You can't review your own task.");
    verify(id, json!(-1)).await.assert_bad("karma_awarded cannot be negative.");
    verify(id, json!(101)).await.assert_bad("karma_awarded can be at most 100.");
    let res = verify(id, json!(50)).await;
    assert_eq!(res.general(), Some("Task verified successfully."));
    let state = || async {
        sqlx::query_as::<_, (bool, Option<i32>)>("SELECT is_verified, karma_awarded FROM intern_task WHERE id = ?")
            .bind(id)
            .fetch_one(&t.pool)
            .await
            .unwrap()
    };
    assert_eq!(state().await, (true, Some(50)));
    let karma: i64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(karma), 0) AS SIGNED) FROM intern_karma_activity_log WHERE task_id = ?",
    )
    .bind(id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(karma, 50);
    let assignee = cast.id(1);
    let wallet = || async {
        sqlx::query_as::<_, (i64, String)>("SELECT karma, created_by FROM wallet WHERE user_id = ?")
            .bind(assignee)
            .fetch_optional(&t.pool)
            .await
            .unwrap()
    };
    assert_eq!(wallet().await, Some((50, cast.id(0).to_owned())), "the missing wallet is created, then credited");
    verify(id, json!(50)).await.assert_bad("Task is already verified.");
    let res = t.json("DELETE", &format!("{MI}/tasks/{id}/"), Some(&lead), &json!({})).await;
    res.assert_bad("Cannot delete a verified task. Revoke verification first.");
    let res = send(t, "PATCH", &lead, &format!("tasks/{id}/"), json!({"hashtag": format!("{hashtag}-two")})).await;
    assert_eq!(
        res.response(),
        &json!({"hashtag": ["A verified task's hashtag can't be changed. Revoke verification first."]})
    );
    send(t, "PATCH", &lead, &format!("tasks/{id}/"), json!({"status": "IN_PROGRESS"})).await.ok();
    assert_eq!(state().await, (false, Some(0)), "a status change takes the verification back");
    assert_eq!(wallet().await.map(|w| w.0), Some(0), "and its karma");
    let res = t.json("DELETE", &format!("{MI}/tasks/{id}/"), Some(&lead), &json!({})).await;
    assert_eq!(res.general(), Some("Task deleted successfully."));
    t.get(&format!("{MI}/tasks/{id}/"), Some(&lead)).await.assert_bad("Task not found.");
}

/// A pending leave of account `i` from today, in `team`; its id.
async fn leave(pool: &sqlx::MySqlPool, cast: &Cast, i: usize, team: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO intern_leave_request (id, user_id, team_id, leave_type, start_date, end_date, duration_days, reason,
                                           status, created_at, updated_at, created_by, updated_by)
         VALUES (?, ?, ?, 'SICK', ?, ?, 2, 'Fever.', 'PENDING', UTC_TIMESTAMP(), UTC_TIMESTAMP(), ?, ?)",
    )
    .bind(&id)
    .bind(cast.id(i))
    .bind(team)
    .bind(today())
    .bind(today() + Duration::days(1))
    .bind(cast.id(i))
    .bind(cast.id(i))
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A pending monthly review of account `i` for last month, in `team`; its id.
async fn monthly(pool: &sqlx::MySqlPool, cast: &Cast, i: usize, team: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let first = today().with_day(1).unwrap() - Duration::days(1);
    let start = first.with_day(1).unwrap();
    sqlx::query(
        "INSERT INTO intern_monthly_review (id, user_id, team_id, year, month, period_start, period_end, monthly_review,
                                            status, created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, 'A good month.', 'PENDING', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(cast.id(i))
    .bind(team)
    .bind(start.year())
    .bind(start.month())
    .bind(start)
    .bind(first)
    .bind(cast.id(i))
    .bind(cast.id(i))
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn leave_timesheets_and_monthly_reviews_are_reviewed_in_scope() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mwl", 3).await;
    let (a, b) = (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await);
    cast.join(&t.pool, &core, 0, &a, true).await;
    cast.join(&t.pool, &core, 1, &a, false).await;
    cast.join(&t.pool, &core, 2, &b, false).await;
    let (lead, admin) = (cast.tok(0).to_owned(), token(&cast.admin));

    // Leave.
    let (theirs, own, other) =
        (leave(&t.pool, &cast, 1, &a).await, leave(&t.pool, &cast, 0, &a).await, leave(&t.pool, &cast, 2, &b).await);
    let res = t.get(&format!("{MI}/leave/"), Some(&lead)).await;
    let ids = column(res.ok(), "id");
    assert!(ids.contains(&theirs) && ids.contains(&own) && !ids.contains(&other), "{ids:?}");
    t.get(&format!("{MI}/leave/{theirs}/"), Some(&lead)).await.ok();
    t.get(&format!("{MI}/leave/{other}/"), Some(&lead)).await.assert_bad("Leave request not found.");
    let review = |id: &str| format!("leave/{id}/review/");
    let res = send(&t, "PATCH", &lead, &review(&theirs), json!({"action": "hold"})).await;
    res.assert_bad("Invalid action. Must be 'approve' or 'reject'.");
    let res = send(&t, "PATCH", &lead, &review(&own), json!({"action": "approve"})).await;
    res.assert_bad("You can't review your own leave request.");
    let res = send(&t, "PATCH", &lead, &review(&other), json!({"action": "approve"})).await;
    res.assert_bad("Pending leave request not found.");
    let res =
        send(&t, "PATCH", &lead, &review(&theirs), json!({"action": "approve", "review_note": " Get well. "})).await;
    assert_eq!(res.general(), Some("Leave request approved successfully."));
    let status: String =
        sqlx::query_scalar("SELECT intern_status FROM user_intern_team_link WHERE user_id = ? AND is_current = 1")
            .bind(cast.id(1))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(status, "ON_LEAVE");
    let kept: String = sqlx::query_scalar("SELECT status FROM intern_leave_request WHERE id = ?")
        .bind(&theirs)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(kept, "APPROVED");
    let logged: (String, String) =
        sqlx::query_as("SELECT action_type, CAST(new_data AS CHAR) FROM system_action_log WHERE entity_id = ?")
            .bind(&theirs)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(logged.0, "INTERN_LEAVE_REVIEW");
    assert_eq!(
        serde_json::from_str::<Value>(&logged.1).unwrap(),
        json!({"action": "approve", "review_note": "Get well."})
    );
    send(&t, "PATCH", &lead, &review(&theirs), json!({"action": "reject"}))
        .await
        .assert_bad("Pending leave request not found.");
    let res = send(&t, "PATCH", &admin, &review(&other), json!({"action": "reject"})).await;
    assert_eq!(res.general(), Some("Leave request rejected successfully."));

    // A timesheet takes a note, never an approval.
    let doing = task(&t.pool, &cast, 2, Some(&b), "NOT_STARTED", false).await;
    let body = json!({"entry_date": today().to_string(), "description": TEXT, "hours": 6,
                      "task": [{"task_id": doing, "status": "ON_HOLD"}]});
    t.json("POST", &format!("{I}/timesheets/"), Some(cast.tok(2)), &body).await.ok();
    let sheet: String = sqlx::query_scalar("SELECT id FROM intern_daily_timesheet WHERE user_id = ?")
        .bind(cast.id(2))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let res = t.get(&format!("{MI}/reviews/timesheets/?team_id={b}"), Some(&admin)).await;
    assert!(column(res.ok(), "id").contains(&sheet), "{}", res.json);
    let res = t.get(&format!("{MI}/reviews/timesheets/"), Some(&lead)).await;
    assert!(!column(res.ok(), "id").contains(&sheet), "another team's timesheet is hidden");
    t.get(&format!("{MI}/reviews/timesheets/?date_from=soon"), Some(&lead))
        .await
        .assert_bad("Invalid date_from. Use YYYY-MM-DD.");
    t.get(&format!("{MI}/reviews/timesheets/{sheet}/review/"), Some(&admin)).await.ok();
    let path = format!("reviews/timesheets/{sheet}/review/");
    let res = send(&t, "PATCH", &admin, &path, json!({"action": "approve"})).await;
    assert!(res.general().unwrap().starts_with("Daily timesheets no longer require approval"), "{}", res.json);
    let res = send(&t, "PATCH", &admin, &path, json!({"review_note": "Nice work."})).await;
    assert_eq!((res.general(), res.ok()["review_note"].as_str()), (Some("Review note saved."), Some("Nice work.")));
    send(&t, "PATCH", &lead, &path, json!({"review_note": "x"})).await.assert_bad("Timesheet not found.");

    // Monthly reviews.
    let (review_a, review_own) = (monthly(&t.pool, &cast, 1, &a).await, monthly(&t.pool, &cast, 0, &a).await);
    let res = t.get(&format!("{MI}/reviews/monthly/"), Some(&lead)).await;
    let ids = column(res.ok(), "id");
    assert!(ids.contains(&review_a), "{ids:?}");
    t.get(&format!("{MI}/reviews/monthly/?month=13"), Some(&lead))
        .await
        .assert_bad("Invalid month. Use a number from 1 to 12.");
    t.get(&format!("{MI}/reviews/monthly/{review_a}/review/"), Some(&lead)).await.ok();
    let path = |id: &str| format!("reviews/monthly/{id}/review/");
    let res = send(&t, "PATCH", &lead, &path(&review_own), json!({"action": "approve"})).await;
    res.assert_bad("You can't review your own monthly review.");
    let res = send(&t, "PATCH", &lead, &path(&review_a), json!({"action": "approve", "review_note": "Good."})).await;
    assert_eq!(
        (res.general(), res.ok()["status"].as_str()),
        (Some("Monthly review approved successfully."), Some("APPROVED"))
    );
    let res = send(&t, "PATCH", &lead, &path(&review_a), json!({"action": "reject"})).await;
    res.assert_bad("Pending monthly review not found.");
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn the_missing_reports_name_who_has_not_submitted() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mwm", 3).await;
    let (a, b) = (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await);
    cast.join(&t.pool, &core, 0, &a, true).await;
    cast.join(&t.pool, &core, 1, &a, false).await;
    cast.join(&t.pool, &core, 2, &b, false).await;
    let (lead, admin) = (cast.tok(0).to_owned(), token(&cast.admin));
    let (m1, m2) = (muid(&t.pool, cast.id(1)).await, muid(&t.pool, cast.id(2)).await);
    let path = format!("{MI}/reviews/timesheets/missing/");
    let res = t.get(&format!("{path}?search={}", cast.mark), Some(&lead)).await;
    let seen = column(res.ok(), "muid");
    assert!(seen.contains(&m1) && !seen.contains(&m2), "{seen:?}");
    assert_eq!(res.ok()["date"], today().to_string());
    let res = t.get(&format!("{path}?team_id={b}&search={}", cast.mark), Some(&admin)).await;
    assert_eq!(column(res.ok(), "muid"), std::slice::from_ref(&m2));
    t.get(&format!("{path}?date=soon"), Some(&lead)).await.assert_bad("Invalid date. Use YYYY-MM-DD.");
    let tomorrow = (today() + Duration::days(1)).to_string();
    t.get(&format!("{path}?date={tomorrow}"), Some(&lead)).await.assert_bad("That day hasn't come yet.");

    let export = format!("{MI}/reviews/timesheets/missing/export/");
    let long = (today() - Duration::days(92)).to_string();
    t.get(&format!("{export}?from={long}&to={}", today()), Some(&lead)).await.assert_bad("At most 92 days per export.");
    let res = t.get(&format!("{export}?from={tomorrow}&to={}", today()), Some(&lead)).await;
    res.assert_bad("from can't be after to.");
    let res = t.get(&format!("{export}?from={}", today() - Duration::days(1)), Some(&lead)).await;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&res.bytes[..]), &mut text).unwrap();
    assert!(text.contains(&m1) && !text.contains(&m2), "{text}");

    let monthly = format!("{MI}/reviews/monthly/missing/");
    let res = t.get(&monthly, Some(&lead)).await;
    assert!(res.ok().get("window_open").is_some(), "{}", res.json);
    t.get(&format!("{monthly}?month=x"), Some(&lead)).await.assert_bad("year and month must be numbers.");
    t.get(&format!("{monthly}?month=13"), Some(&lead))
        .await
        .assert_bad("Use a year from 2000 to 2100 and a month from 1 to 12.");
    let next = today().with_day(1).unwrap() + Duration::days(40);
    let res = t.get(&format!("{monthly}?year={}&month={}", next.year(), next.month()), Some(&lead)).await;
    res.assert_bad("That month hasn't started yet.");
    let monthly_export = format!("{MI}/reviews/monthly/missing/export/");
    t.get(&format!("{monthly_export}?from=x"), Some(&lead)).await.assert_bad("from and to must be months (YYYY-MM).");
    let res = t.get(&format!("{monthly_export}?from=2020-01&to=2023-01"), Some(&lead)).await;
    res.assert_bad("At most 24 months per export.");
    let res = t.get(&monthly_export, Some(&lead)).await;
    assert_eq!(res.status, axum::http::StatusCode::OK);
    cast.finish(&t.pool).await;
}
