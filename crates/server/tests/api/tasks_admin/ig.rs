//! IG-lead submissions: who may submit, the form, edits that send a task
//! back to review, deletes, the history and the reviewers' notes.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{Staff, UNSTAFFED, cleanup, first, history, insert_task, mark_ig_lead, task_id};
use crate::common::{Fixture, pick, token};

const MARK: &str = "#w2-ig-";
const IG: &str = "dashboard/ig/tasks";
/// The seeded group `IOT` (cluster `coder`), whose lead role exists.
const IOT: &str = "6d21f4cd-a185-4c8e-a8ea-37f7523d2a54";
const OTHER_IG: &str = "736a947a-843f-4da7-b1ee-daffcc3d5506";
const REVIEW_PAGE: &str = "/dashboard/management/tasks/task-verification";

async fn grant(pool: &MySqlPool, user: &str, role: &str) {
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active)
         SELECT UUID(), ?, r.id, 1, ?, UTC_TIMESTAMP(), 1 FROM role r WHERE r.title = ?",
    )
    .bind(user)
    .bind(user)
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
}

async fn tidy(pool: &MySqlPool, lead: &Fixture, reviewer: &Fixture) {
    for (sql, id) in [
        (
            "DELETE rl FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = ? AND r.title = 'IOT IGLead'",
            &lead.id,
        ),
        (
            "DELETE rl FROM user_role_link rl JOIN role r ON r.id = rl.role_id
             WHERE rl.user_id = ? AND r.title = 'coder ClusterIGLead'",
            &reviewer.id,
        ),
        ("DELETE FROM notification WHERE created_by = ?", &lead.id),
    ] {
        sqlx::query(sql).bind(id).execute(pool).await.unwrap();
    }
    cleanup(pool, MARK).await;
}

/// The reviewer's notes from the lead: `(title, url, button)`.
async fn notes(pool: &MySqlPool, reviewer: &str, lead: &str) -> Vec<(String, Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT title, url, button FROM notification WHERE user_id = ? AND created_by = ? ORDER BY created_at, title",
    )
    .bind(reviewer)
    .bind(lead)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

/// Refusals and the form's rules on a create.
async fn create_rules(s: &Staff, lead: &str, ty: &str) {
    let list = format!("{IG}/");
    let res = s.t.json("GET", &list, Some(&s.plain_token), &json!({})).await;
    assert_eq!(res.json["message"]["general"], json!(["You do not have permission to access IG tasks."]));
    let res = s.t.json("POST", &list, Some(&s.plain_token), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = s.t.json("POST", &list, Some(lead), &json!({"usage_count": 5, "active": true})).await;
    assert_eq!(
        res.json["message"],
        json!({"general": [], "active": ["This field cannot be set by IG Leads."],
               "usage_count": ["This field cannot be set by IG Leads."]})
    );
    let res = s.t.json("POST", &list, Some(lead), &json!({"ig": OTHER_IG})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "a group the caller does not lead");
    let res = s.t.json("POST", &list, Some(lead), &json!({"discord_link": "javascript:x", "karma": 0})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        keys(&res.json["message"]),
        ["general", "hashtag", "discord_link", "title", "karma", "type", "ig"],
        "errors in the serializer's order: {}",
        res.json
    );
    let body =
        json!({"hashtag": format!("{MARK}x"), "title": "x", "karma": 5, "type": ty, "ig": IOT, "skill_ids": ["nope"]});
    let res = s.t.json("POST", &list, Some(lead), &body).await;
    assert_eq!(res.json["message"]["skill_ids"], json!(["Invalid or inactive skill IDs: nope"]));
    let skills = |ids: Value| json!({"hashtag": format!("{MARK}x"), "title": "x", "karma": 5, "type": ty, "ig": IOT, "skill_ids": ids});
    let res = s.t.json("POST", &list, Some(lead), &skills(json!(["nope", " nope ", "nope2", "nope"]))).await;
    assert_eq!(res.json["message"]["skill_ids"], json!(["Invalid or inactive skill IDs: nope, nope2"]), "each once");
    let many: Vec<String> = (0..101).map(|i| format!("s{i}")).collect();
    let res = s.t.json("POST", &list, Some(lead), &skills(json!(many))).await;
    assert_eq!(
        res.json["message"]["skill_ids"],
        json!(["Ensure this field has no more than 100 elements."]),
        "W2-TSK-30"
    );
}

/// A lead reaches only tasks of a group they lead that came from an IG lead.
async fn out_of_reach(s: &Staff, lead: &Fixture, ty: &str) {
    let pool = &s.t.pool;
    let lead_token = token(lead);
    let body = json!({"hashtag": format!("{MARK}a"), "title": "x", "karma": 5, "type": ty, "ig": IOT});
    let res = s.t.json("POST", &format!("{IG}/"), Some(&lead_token), &body).await;
    assert_eq!(res.json["message"]["hashtag"], json!(["A task with this hashtag already exists."]), "{}", res.json);
    let other = insert_task(pool, &format!("{MARK}other"), &lead.id, &lead.id, "pending").await;
    sqlx::query("UPDATE task_list SET ig_id = ? WHERE id = ?").bind(OTHER_IG).bind(&other).execute(pool).await.unwrap();
    mark_ig_lead(pool, &other, &lead.id).await;
    let staff = insert_task(pool, &format!("{MARK}staff"), &lead.id, &lead.id, "pending").await;
    sqlx::query("UPDATE task_list SET ig_id = ? WHERE id = ?").bind(IOT).bind(&staff).execute(pool).await.unwrap();
    for (id, why) in [(other, "another group's task"), (staff, "a task no IG lead submitted")] {
        let res = s.t.json("PATCH", &format!("{IG}/{id}/"), Some(&lead_token), &json!({"title": "x"})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{why}: {}", res.json);
    }
}

/// An approved task stays; a pending one is withdrawn, its history kept.
async fn approved_and_withdrawn(s: &Staff, lead_token: &str, id: &str) {
    let pool = &s.t.pool;
    let one = format!("{IG}/{id}/");
    let hist = format!("{IG}/{id}/history/");
    sqlx::query("UPDATE task_list SET approval_status = 'approved' WHERE id = ?").bind(id).execute(pool).await.unwrap();
    let res = s.t.json("PATCH", &one, Some(lead_token), &json!({"title": "x"})).await;
    assert_eq!(res.json["message"]["general"], json!(["Cannot edit an approved task."]));
    let res = s.t.json("DELETE", &one, Some(lead_token), &json!({})).await;
    assert_eq!(res.json["message"]["general"], json!(["Cannot delete an approved task."]));
    sqlx::query("UPDATE task_list SET approval_status = 'pending' WHERE id = ?").bind(id).execute(pool).await.unwrap();
    let res = s.t.json("DELETE", &one, Some(lead_token), &json!({})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    assert_eq!(res.json["response"]["task_id"], id);
    let stored: chrono::NaiveDateTime =
        sqlx::query_scalar("SELECT deleted_at FROM task_list WHERE id = ?").bind(id).fetch_one(pool).await.unwrap();
    let shown = stored.format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
    assert_eq!(res.json["response"]["deleted_at"], shown, "to the second, as stored");
    let res = s.t.json("GET", &one, Some(lead_token), &json!({})).await;
    assert_eq!((res.status, &res.json["message"]["general"]), (StatusCode::NOT_FOUND, &json!(["Task not found."])));
    let res = s.t.json("GET", &hist, Some(lead_token), &json!({})).await;
    assert_eq!(res.json["response"]["data"].as_array().map(Vec::len), Some(4), "a deleted task keeps its history");
}

#[tokio::test]
async fn ig_leads_submit_edit_and_withdraw_tasks() {
    let Some(s) = Staff::start(7).await else { return };
    let pool = &s.t.pool;
    let lead = pick(pool, UNSTAFFED, 8).await;
    let reviewer = pick(pool, UNSTAFFED, 9).await;
    tidy(pool, &lead, &reviewer).await;
    grant(pool, &lead.id, "IOT IGLead").await;
    grant(pool, &reviewer.id, "coder ClusterIGLead").await;
    let lead_token = token(&lead);
    let ty = first(pool, "SELECT id FROM task_type WHERE title NOT LIKE '#w2%' ORDER BY id LIMIT 1").await;
    let skill = first(pool, "SELECT id FROM skill WHERE is_active = 1 ORDER BY id LIMIT 1").await;
    create_rules(&s, &lead_token, &ty).await;

    let form = format!("hashtag={MARK}a&title=W2+IG&karma=5&type={ty}&ig={IOT}&skill_ids={skill}");
    let res = s.t.form("POST", &format!("{IG}/"), Some(&lead_token), &form).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    assert_eq!(res.json["message"]["general"], json!(["Task submitted for verification."]));
    assert_eq!(res.json["response"]["approval_status"], "pending");
    assert_eq!(res.json["response"]["active"], false);
    let id = task_id(pool, &format!("{MARK}a")).await;
    let times: (chrono::NaiveDateTime, chrono::NaiveDateTime) =
        sqlx::query_as("SELECT created_at, requested_at FROM task_list WHERE id = ?")
            .bind(&id)
            .fetch_one(pool)
            .await
            .unwrap();
    let shown = |t: chrono::NaiveDateTime| t.format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
    let answer = &res.json["response"];
    assert_eq!((&answer["created_at"], &answer["requested_at"]), (&json!(shown(times.0)), &json!(shown(times.1))));
    let row: (i32, i32, String) =
        sqlx::query_as("SELECT usage_count, bonus_karma, requested_by FROM task_list WHERE id = ?")
            .bind(&id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(row, (1, 0, lead.id.clone()));
    assert_eq!(history(pool, &id).await["TASK_CREATE"]["submission_source"], "ig_lead");
    let first_note = ("New IG Task Pending".to_owned(), Some(REVIEW_PAGE.to_owned()), Some("Review".to_owned()));
    assert_eq!(notes(pool, &reviewer.id, &lead.id).await, std::slice::from_ref(&first_note), "W2-TSK-10");
    out_of_reach(&s, &lead, &ty).await;

    let res = s.t.json("GET", &format!("{IG}/?search={}", &MARK[1..]), Some(&lead_token), &json!({})).await;
    assert_eq!(res.json["response"]["data"].as_array().map(Vec::len), Some(1), "{}", res.json);
    let item = &res.json["response"]["data"][0];
    assert_eq!(keys(item).len(), 29);
    assert_eq!(item["skills"][0]["id"], skill);
    let one = format!("{IG}/{id}/");
    let res = s.t.json("GET", &one, Some(&lead_token), &json!({})).await;
    assert_eq!((res.status, &res.json["response"]["id"]), (StatusCode::OK, &json!(id)));

    let res = s.t.json("PATCH", &one, Some(&lead_token), &json!({"title": "W2 IG edited"})).await;
    assert_eq!(
        res.json["message"]["general"],
        json!(["Task updated and resubmitted for verification."]),
        "{}",
        res.json
    );
    assert_eq!(res.json["response"]["title"], "W2 IG edited");
    let res = s.t.json("PUT", &one, Some(&lead_token), &json!({"title": "W2"})).await;
    assert_eq!(keys(&res.json["message"]), ["general", "hashtag", "karma", "type", "ig"], "PUT is a full update");
    sqlx::query("UPDATE task_list SET approval_status = 'rejected', rejection_reason = 'no' WHERE id = ?")
        .bind(&id)
        .execute(pool)
        .await
        .unwrap();
    let res = s.t.json("PATCH", &one, Some(&lead_token), &json!({"description": "fixed"})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    assert_eq!(res.json["response"]["rejection_reason"], Value::Null);
    let log = history(pool, &id).await;
    assert!(log.contains_key("TASK_UPDATE") && log.contains_key("TASK_RESUBMIT"));
    let titles: Vec<String> = notes(pool, &reviewer.id, &lead.id).await.into_iter().map(|n| n.0).collect();
    assert_eq!(titles.iter().filter(|t| *t == "IG Task Resubmitted").count(), 1, "{titles:?}");
    assert_eq!(titles.len(), 3);

    let hist = format!("{IG}/{id}/history/");
    sqlx::query(
        "UPDATE system_action_log SET created_at = created_at - INTERVAL 1 MINUTE
         WHERE entity_id = ? AND action_type = 'TASK_CREATE'",
    )
    .bind(&id)
    .execute(pool)
    .await
    .unwrap();
    let res = s.t.json("GET", &hist, Some(&lead_token), &json!({})).await;
    let actions: Vec<&str> =
        res.json["response"]["data"].as_array().unwrap().iter().map(|r| r["action_type"].as_str().unwrap()).collect();
    assert_eq!(actions.len(), 3, "{}", res.json);
    assert_eq!(actions.last(), Some(&"TASK_CREATE"), "newest first: {actions:?}");
    assert_eq!(res.json["response"]["data"][0]["actor"]["id"], lead.id);
    let res = s.t.json("GET", &hist, Some(&s.plain_token), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = s.t.json("GET", &format!("{hist}?date_from=nope"), Some(&s.admin_token), &json!({})).await;
    assert_eq!(res.json["message"]["general"], json!(["Invalid date_from format. Use ISO-8601."]));

    approved_and_withdrawn(&s, &lead_token, &id).await;
    tidy(pool, &lead, &reviewer).await;
}
