//! Staff task administration: the form's rules, the lists, edits, soft
//! deletes, the history rows and the requester's notification.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{Staff, T, cleanup};

/// The first seeded `column` of `table` matching `filter`.
async fn first(pool: &MySqlPool, sql: &str) -> String {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).fetch_one(pool).await.unwrap()
}

/// The id of the task with this hashtag.
async fn task_id(pool: &MySqlPool, hashtag: &str) -> String {
    sqlx::query_scalar("SELECT id FROM task_list WHERE hashtag = ?").bind(hashtag).fetch_one(pool).await.unwrap()
}

/// The task's history: each action and its `new_data`, by action (rows of
/// one second have no order).
async fn history(pool: &MySqlPool, id: &str) -> std::collections::BTreeMap<String, Value> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT action_type, CAST(new_data AS CHAR) FROM system_action_log
         WHERE entity_name = 'task_list' AND entity_id = ?",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter().map(|(a, d)| (a, d.map_or(Value::Null, |d| serde_json::from_str(&d).unwrap()))).collect()
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

const FORM_KEYS: [&str; 19] = [
    "hashtag",
    "discord_link",
    "title",
    "description",
    "karma",
    "channel",
    "type",
    "active",
    "variable_karma",
    "usage_count",
    "level",
    "org",
    "ig",
    "event",
    "updated_by",
    "created_by",
    "bonus_karma",
    "bonus_time",
    "event_id",
];

/// The form's field rules (W2-TSK-14, W2-TSK-26) and the event check.
async fn form_rules(s: &Staff, ty: &str) {
    let (admin, list) = (Some(s.admin_token.as_str()), format!("{T}/"));
    let res = s.t.json("POST", &list, Some(&s.plain_token), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res =
        s.t.json(
            "POST",
            &list,
            admin,
            &json!({"karma": 0, "usage_count": 0, "bonus_karma": -1,
        "discord_link": "javascript:alert(1)", "event_id": "nope"}),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(
        res.json["message"],
        json!({
            "general": [],
            "hashtag": ["This field is required."],
            "discord_link": ["Enter a valid URL."],
            "title": ["This field is required."],
            "karma": ["Ensure this value is greater than or equal to 1."],
            "type": ["This field is required."],
            "usage_count": ["Ensure this value is greater than or equal to 1."],
            "bonus_karma": ["Ensure this value is greater than or equal to 0."],
            "event_id": ["Invalid event id."],
        }),
        "errors in the serializer's field order, with W2-TSK-14 and W2-TSK-26"
    );
    let res =
        s.t.json(
            "POST",
            &list,
            admin,
            &json!({"hashtag": "#x", "title": "x", "type": ty,
        "event_id": "6f1c2d3e-0000-4000-8000-0000000000ab"}),
        )
        .await;
    assert_eq!(
        res.json["message"],
        json!({"general": [], "event_id": ["Selected event does not exist or is not accessible."]})
    );
}

/// A form body: a missing boolean is false, repeated `skill_ids` count (W2-TSK-15).
async fn form_create(s: &Staff, ty: &str, skill: &str, mark: &str) {
    let (pool, admin, list) = (&s.t.pool, Some(s.admin_token.as_str()), format!("{T}/"));
    let form = format!("hashtag={mark}b&title=W2+form&type={ty}&skill_ids={skill}&skill_ids=nope");
    let res = s.t.form("POST", &list, admin, &form).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    let (active, skills): (bool, i64) = sqlx::query_as(
        "SELECT active <> 0, (SELECT COUNT(*) FROM task_skill_link k WHERE k.task_id = t.id) FROM task_list t WHERE hashtag = ?",
    )
    .bind(format!("{mark}b"))
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        (active, skills),
        (false, 1),
        "a form's missing boolean is false; its repeated skill_ids count (W2-TSK-15)"
    );
}

#[tokio::test]
async fn staff_create_read_edit_and_delete_tasks() {
    const MARK: &str = "#w2-staff-";
    let Some(s) = Staff::start(2).await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let admin = Some(s.admin_token.as_str());
    let ty = first(pool, "SELECT id FROM task_type WHERE title NOT LIKE '#w2%' ORDER BY id LIMIT 1").await;
    let skill = first(pool, "SELECT id FROM skill WHERE is_active = 1 ORDER BY id LIMIT 1").await;
    let list = format!("{T}/");

    form_rules(&s, &ty).await;
    let hashtag = format!("{MARK}a");
    let body = json!({"hashtag": format!("  {hashtag} "), "title": "W2 staff", "type": ty, "karma": 5,
        "created_by": s.plain.id, "skill_ids": [skill, "nope"]});
    let res = s.t.json("POST", &list, admin, &body).await;
    assert_eq!((res.status, res.general()), (StatusCode::OK, Some("Task Created Successfully")), "{}", res.json);
    let id = task_id(pool, &hashtag).await;
    let stored: (String, String, bool, Option<i32>, i64) = sqlx::query_as(
        "SELECT created_by, approval_status, active <> 0, bonus_karma,
                (SELECT COUNT(*) FROM task_skill_link k WHERE k.task_id = t.id) FROM task_list t WHERE id = ?",
    )
    .bind(&id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(stored, (s.admin.id.clone(), "approved".into(), true, None, 1), "created_by from the token (W2-TSK-13)");
    let log = history(pool, &id).await;
    assert_eq!(log.len(), 1);
    assert_eq!(log["TASK_CREATE"]["submission_source"], json!("platform"));
    assert_eq!(log["TASK_CREATE"]["skill_ids"], json!([skill]));

    let res =
        s.t.json("POST", &list, admin, &json!({"hashtag": hashtag.to_uppercase(), "title": "x", "type": ty})).await;
    assert_eq!(
        res.json["message"],
        json!({"general": [], "hashtag": ["A task with this hashtag already exists."]}),
        "W2-TSK-4"
    );

    let one = format!("{T}/{id}/");
    let got = s.t.get(&one, admin).await.ok().clone();
    assert_eq!(keys(&got), FORM_KEYS);
    assert_eq!((&got["hashtag"], &got["type"], &got["karma"]), (&json!(hashtag), &json!(ty), &json!(5)));

    let res = s.t.get(&format!("{list}?search=w2-staff-a"), admin).await;
    let rows = res.ok()["data"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["skills"][0]["id"], json!(skill));
    assert_eq!(rows[0]["total_karma_gainers"], 0);
    let found = |path: String| {
        let t = &s.t;
        async move {
            let res = t.get(&format!("{path}?search=w2-staff-a&task_source=platform"), admin).await;
            res.ok()["data"].as_array().unwrap().len()
        }
    };
    assert_eq!((found(format!("{T}/active/")).await, found(format!("{T}/inactive/")).await), (1, 0));

    let res =
        s.t.json(
            "PUT",
            &one,
            admin,
            &json!({"active": false, "karma": null, "skill_ids": [],
        "created_by": s.plain.id}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    let form = &res.json["message"]["general"][0];
    assert_eq!(
        (&form["active"], &form["karma"], &form["created_by"]),
        (&json!(false), &Value::Null, &json!(s.admin.id))
    );
    assert_eq!(res.response(), &json!({}));
    let log = history(pool, &id).await;
    assert_eq!((log.len(), &log["TASK_UPDATE"]["skill_ids"]), (2, &json!([])));
    assert_eq!(found(format!("{T}/inactive/")).await, 1);

    let res = s.t.json("DELETE", &one, admin, &Value::Null).await;
    assert_eq!(res.general(), Some("Task deleted successfully"), "{}", res.json);
    let res = s.t.get(&one, admin).await;
    assert_eq!(
        (res.status, &res.json["statusCode"], res.general()),
        (StatusCode::NOT_FOUND, &json!(404), Some("Task not found."))
    );
    let log = history(pool, &id).await;
    assert_eq!(log["TASK_DELETE"]["is_deleted"], json!(true));
    let res = s.t.json("POST", &list, admin, &json!({"hashtag": hashtag, "title": "x", "type": ty})).await;
    assert_eq!(res.json["message"], json!({"general": [], "hashtag": ["This hashtag was used by a deleted task."]}));

    form_create(&s, &ty, &skill, MARK).await;
    cleanup(pool, MARK).await;
}

/// Inserts a task with this hashtag, requested by `requester`, and returns its id.
async fn insert_task(pool: &MySqlPool, hashtag: &str, by: &str, requester: &str, status: &str) -> String {
    let ty = first(pool, "SELECT id FROM task_type WHERE title NOT LIKE '#w2%' ORDER BY id LIMIT 1").await;
    let ig = first(pool, "SELECT id FROM interest_group WHERE status = 'active' ORDER BY id LIMIT 1").await;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO task_list (id, hashtag, title, type_id, ig_id, active, approval_status, requested_by,
                                updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, 'W2 submitted', ?, ?, 0, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(hashtag)
    .bind(ty)
    .bind(ig)
    .bind(status)
    .bind(requester)
    .bind(by)
    .bind(by)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Marks a task as an IG lead's submission (its history says so).
async fn mark_ig_lead(pool: &MySqlPool, id: &str, actor: &str) {
    sqlx::query(
        "INSERT INTO system_action_log (id, action_type, actor_user_id, entity_name, entity_id, new_data, created_at)
         VALUES (UUID(), 'TASK_CREATE', ?, 'task_list', ?, JSON_OBJECT('submission_source', 'ig_lead'), UTC_TIMESTAMP())",
    )
    .bind(actor)
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn unapproved_tasks_stay_inactive_and_system_tasks_stay() {
    const MARK: &str = "#w2-gate-";
    const SYSTEM: &str = "#social_w2gate";
    let Some(s) = Staff::start(3).await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    cleanup(pool, SYSTEM).await;
    sqlx::query("DELETE FROM notification WHERE user_id = ? AND title = 'Task Deleted'")
        .bind(&s.plain.id)
        .execute(pool)
        .await
        .unwrap();
    let admin = Some(s.admin_token.as_str());

    let id = insert_task(pool, &format!("{MARK}a"), &s.admin.id, &s.plain.id, "pending").await;
    let one = format!("{T}/{id}/");
    s.t.json("PUT", &one, admin, &json!({"active": true}))
        .await
        .assert_bad("Pending or unapproved tasks cannot be activated outside verification.");
    let res = s.t.get(&format!("{T}/?search=w2-gate-a&task_source=ig_lead"), admin).await;
    assert_eq!(res.ok()["data"].as_array().unwrap().len(), 0);
    mark_ig_lead(pool, &id, &s.plain.id).await;
    let res = s.t.get(&format!("{T}/?search=w2-gate-a&task_source=ig_lead"), admin).await;
    assert_eq!(res.ok()["data"].as_array().unwrap().len(), 1);
    let res = s.t.get(&format!("{T}/?search=w2-gate-a&task_source=company"), admin).await;
    assert_eq!(res.ok()["data"].as_array().unwrap().len(), 0);
    s.t.json("PUT", &one, admin, &json!({"active": true}))
        .await
        .assert_bad("Pending or unapproved IG Lead tasks cannot be activated outside verification.");

    let res = s.t.json("DELETE", &one, admin, &Value::Null).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    let note: (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT description, url, button FROM notification WHERE user_id = ? AND title = 'Task Deleted'",
    )
    .bind(&s.plain.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(note.0.starts_with("Your task \"W2 submitted\" was deleted by "), "{note:?}");
    assert_eq!((note.1.as_deref(), note.2.as_deref()), (Some("/dashboard/ig/tasks/"), Some("View")));

    let system = insert_task(pool, SYSTEM, &s.admin.id, &s.admin.id, "approved").await;
    let path = format!("{T}/{system}/");
    let res = s.t.json("PUT", &path, admin, &json!({"hashtag": "#social_renamed"})).await;
    assert_eq!(
        res.json["message"],
        json!({"general": [], "hashtag": ["This is a system task: its hashtag cannot be changed."]})
    );
    let res = s.t.json("PUT", &path, admin, &json!({"hashtag": SYSTEM, "title": "W2 kept"})).await;
    assert_eq!(res.status, StatusCode::OK, "the same hashtag may be sent back: {}", res.json);
    s.t.json("DELETE", &path, admin, &Value::Null).await.assert_bad("This is a system task and cannot be deleted.");

    sqlx::query("DELETE FROM notification WHERE user_id = ? AND title = 'Task Deleted'")
        .bind(&s.plain.id)
        .execute(pool)
        .await
        .unwrap();
    cleanup(pool, MARK).await;
    cleanup(pool, SYSTEM).await;
}
