//! Create, edit and delete.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{ADMIN, Crew, HOLDER, MAIL, OTHER, op};
use crate::common::{at_once, wait_for_worker_job, worker_bodies};
use crate::openapi::conforms;

fn today_prefix() -> String {
    vouchers::code::prefix(chrono::Utc::now().date_naive())
}

fn serial(code: &str) -> u64 {
    code[7..].parse().unwrap()
}

#[tokio::test]
async fn create_issues_an_audited_voucher_and_queues_its_mail() {
    let Some(c) = Crew::start().await else { return };
    let (task_id, tag) = c.task("a", false).await;
    let body = json!({"user": c.muid(HOLDER), "task": tag.to_uppercase(), "karma": "2147483647", "month": "May", "week": "W1"});
    let res = c.json("POST", "create/", ADMIN, &body).await;
    assert_eq!(res.general(), Some("Voucher created successfully"), "{}", res.json);
    conforms("POST", &op("create/"), &res);
    let v = res.ok().clone();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, vouchers::rows::COLUMNS);
    let code = v["code"].as_str().unwrap();
    assert!(code.starts_with(&today_prefix()) && code.len() >= 11, "{code}");
    assert_eq!(
        (&v["user"], &v["task"], &v["hashtag"], &v["karma"], &v["month"], &v["week"], &v["claimed"]),
        (
            &json!("Throwaway"),
            &json!(format!("{} task a", c.mark)),
            &json!(tag),
            &json!(2_147_483_647),
            &json!("May"),
            &json!("W1"),
            &json!(false)
        )
    );
    assert_eq!(
        (&v["created_by"], &v["updated_by"], &v["muid"]),
        (&json!("Throwaway"), &json!("Throwaway"), &json!(c.muid(HOLDER)))
    );
    assert!(v["created_at"].as_str().unwrap().ends_with('Z') && v["description"].is_null() && v["event"].is_null());
    let stored: (String, String, String) =
        sqlx::query_as("SELECT user_id, task_id, created_by FROM voucher_log WHERE id = ?")
            .bind(v["id"].as_str().unwrap())
            .fetch_one(c.pool())
            .await
            .unwrap();
    assert_eq!(stored, (c.id(HOLDER).to_owned(), task_id, c.id(ADMIN).to_owned()));
    assert_eq!(c.audit(code).await, [("VOUCHER_CREATE".to_owned(), c.id(ADMIN).to_owned())]);
    wait_for_worker_job(MAIL, &json!([v["id"], "create"])).await;

    // The same holder, task, month and week again this year.
    let res = c.json("POST", "create/", ADMIN, &body).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"]["non_field_errors"], json!([vouchers::form::DUPLICATE]), "{}", res.json);
    // By email, another week: a new voucher; the alias route `''` creates too.
    let email: String = sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?")
        .bind(c.id(HOLDER))
        .fetch_one(c.pool())
        .await
        .unwrap();
    let body = json!({"user": email.to_uppercase(), "task": tag, "karma": 1, "month": "May", "week": "W2"});
    let second = c.json("POST", "", ADMIN, &body).await.ok().clone();
    assert!(serial(second["code"].as_str().unwrap()) > serial(code), "codes only grow");
    c.finish().await;
}

#[tokio::test]
async fn create_refuses_bad_fields_self_issue_and_deleted_tasks() {
    let Some(c) = Crew::start().await else { return };
    let (_, live) = c.task("l", false).await;
    let (_, gone) = c.task("g", true).await;
    let base = json!({"user": c.muid(HOLDER), "task": live, "karma": 5, "month": "June", "week": "W3"});
    let with = |key: &str, value: Value| {
        let mut b = base.clone();
        b[key] = value;
        b
    };
    let fields = |res: &crate::common::Res| res.json["message"].clone();
    let res = c.json("POST", "create/", ADMIN, &with("user", json!(c.muid(ADMIN)))).await;
    assert_eq!(fields(&res)["user"], json!([vouchers::form::SELF_ISSUE]), "{}", res.json);
    let res = c.json("POST", "create/", ADMIN, &with("user", json!("nobody@mulearn"))).await;
    assert_eq!(fields(&res)["user"], json!(["Enter a valid user"]));
    let res = c.json("POST", "create/", ADMIN, &with("task", json!(gone))).await;
    assert_eq!(fields(&res)["task"], json!(["Enter a valid task"]), "deleted tasks are refused");
    for karma in [json!(0), json!(-4), json!(2_147_483_648_i64)] {
        let res = c.json("POST", "create/", ADMIN, &with("karma", karma)).await;
        assert_eq!(fields(&res)["karma"], json!(["Enter a valid karma"]), "{}", res.json);
    }
    let res = c.json("POST", "create/", ADMIN, &json!({"user": c.muid(HOLDER), "admin": true})).await;
    assert_eq!(fields(&res), json!({"general": [], "admin": ["Unknown field."]}));
    let res = c.json("POST", "create/", ADMIN, &json!({})).await;
    assert_eq!(fields(&res)["week"], json!(["week field must not be left blank."]));
    conforms("POST", &op("create/"), &res);
    crate::common::suspended(c.pool(), c.id(HOLDER), true).await;
    let res = c.json("POST", "create/", ADMIN, &base).await;
    assert_eq!(fields(&res)["user"], json!(["Enter a valid user"]), "only active accounts hold vouchers");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voucher_log WHERE created_by = ?")
        .bind(c.id(ADMIN))
        .fetch_one(c.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    c.finish().await;
}

#[tokio::test]
async fn edits_change_only_unclaimed_vouchers_and_mail_on_a_visible_change() {
    let Some(c) = Crew::start().await else { return };
    let (_, tag) = c.task("e", false).await;
    let (other_task, other_tag) = c.task("f", false).await;
    let v = c.create(HOLDER, &tag, "July", "W1").await;
    let id = v["id"].as_str().unwrap();
    let path = format!("update/{id}/");
    let res =
        c.json("PATCH", &path, ADMIN, &json!({"new_user": c.muid(OTHER), "hashtag": other_tag, "new_karma": 9})).await;
    assert_eq!(res.general(), Some("Voucher updated successfully"), "{}", res.json);
    conforms("PATCH", &op("update/{id}/"), &res);
    let edited = res.ok();
    assert_eq!((&edited["code"], &edited["karma"], &edited["hashtag"]), (&v["code"], &json!(9), &json!(other_tag)));
    assert_eq!(edited["muid"], c.muid(OTHER));
    let task: String =
        sqlx::query_scalar("SELECT task_id FROM voucher_log WHERE id = ?").bind(id).fetch_one(c.pool()).await.unwrap();
    assert_eq!(task, other_task);
    wait_for_worker_job(MAIL, &json!([id, "update"])).await;
    let code = v["code"].as_str().unwrap();
    assert_eq!(
        c.audit(code).await.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>(),
        ["VOUCHER_CREATE", "VOUCHER_UPDATE"]
    );

    // Nothing the mail shows changed: no second update mail. The alias route edits too.
    let before = worker_bodies(MAIL).await.iter().filter(|b| b[0] == json!([id, "update"])).count();
    c.json("PATCH", &format!("delete/{id}/"), ADMIN, &json!({"new_karma": 9})).await.ok();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let after = worker_bodies(MAIL).await.iter().filter(|b| b[0] == json!([id, "update"])).count();
    assert_eq!(before, after);

    let res = c.json("PATCH", &path, ADMIN, &json!({"new_user": c.muid(ADMIN)})).await;
    assert_eq!(res.json["message"]["new_user"], json!([vouchers::form::SELF_ISSUE]));
    let res = c.json("PATCH", &path, ADMIN, &json!({"new_karma": 0})).await;
    assert_eq!(res.json["message"]["new_karma"], json!(["Enter a valid karma"]));
    // A second voucher may not be moved onto the first's key.
    let w = c.create(OTHER, &other_tag, "July", "W2").await;
    let res =
        c.json("PATCH", &format!("update/{}/", w["id"].as_str().unwrap()), ADMIN, &json!({"new_week": "W1"})).await;
    assert_eq!(res.json["message"]["non_field_errors"], json!([vouchers::form::DUPLICATE]), "{}", res.json);

    c.claim(id).await;
    c.json("PATCH", &path, ADMIN, &json!({"new_karma": 3})).await.assert_bad("Voucher Not available");
    c.json("PATCH", "update/no-such-voucher/", ADMIN, &json!({"bad": 1})).await.assert_bad("Voucher Not available");
    let karma: i32 =
        sqlx::query_scalar("SELECT karma FROM voucher_log WHERE id = ?").bind(id).fetch_one(c.pool()).await.unwrap();
    assert_eq!(karma, 9, "a claimed voucher keeps its karma");
    c.finish().await;
}

#[tokio::test]
async fn editing_a_voucher_held_by_the_caller_is_refused() {
    let Some(c) = Crew::start().await else { return };
    let (_, tag) = c.task("s", false).await;
    let v = c.create(HOLDER, &tag, "March", "W4").await;
    let id = v["id"].as_str().unwrap();
    sqlx::query("UPDATE voucher_log SET user_id = ? WHERE id = ?")
        .bind(c.id(ADMIN))
        .bind(id)
        .execute(c.pool())
        .await
        .unwrap();
    let res = c.json("PATCH", &format!("update/{id}/"), ADMIN, &json!({"new_karma": 50})).await;
    assert_eq!(res.json["message"]["non_field_errors"], json!([vouchers::form::SELF_ISSUE]), "{}", res.json);
    c.finish().await;
}

#[tokio::test]
async fn deletes_remove_unclaimed_vouchers_and_their_codes_stay_retired() {
    let Some(c) = Crew::start().await else { return };
    let (_, tag) = c.task("d", false).await;
    let v = c.create(HOLDER, &tag, "August", "W5").await;
    let (id, code) = (v["id"].as_str().unwrap(), v["code"].as_str().unwrap());
    let res = c.json("DELETE", &format!("delete/{id}/"), ADMIN, &Value::Null).await;
    assert_eq!(res.general(), Some("Voucher successfully deleted"));
    conforms("DELETE", &op("delete/{id}/"), &res);
    res.ok();
    assert_eq!(
        c.audit(code).await.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>(),
        ["VOUCHER_CREATE", "VOUCHER_DELETE"]
    );
    let old: String = sqlx::query_scalar(
        "SELECT CAST(old_data AS CHAR) FROM system_action_log WHERE entity_id = ? AND action_type = 'VOUCHER_DELETE'",
    )
    .bind(code)
    .fetch_one(c.pool())
    .await
    .unwrap();
    let old: Value = serde_json::from_str(&old).unwrap();
    assert_eq!((&old["id"], &old["code"]), (&json!(id), &json!(code)));
    c.json("DELETE", &format!("delete/{id}/"), ADMIN, &Value::Null).await.assert_bad("Invalid Voucher");
    // The next voucher of the day never takes the deleted code back.
    let next = c.create(HOLDER, &tag, "August", "W5").await;
    assert!(serial(next["code"].as_str().unwrap()) > serial(code), "{} after {code}", next["code"]);
    c.claim(next["id"].as_str().unwrap()).await;
    let alias = format!("update/{}/", next["id"].as_str().unwrap());
    c.json("DELETE", &alias, ADMIN, &Value::Null)
        .await
        .assert_bad("Cannot delete a voucher that has already been claimed.");
    c.finish().await;
}

#[tokio::test]
async fn creates_at_once_take_distinct_codes() {
    let Some(c) = Crew::start().await else { return };
    let (_, tag) = c.task("c", false).await;
    let token = c.tok(ADMIN).unwrap().to_owned();
    let requests: Vec<(String, Value)> = ["January", "February", "March", "April", "May", "June"]
        .iter()
        .map(|m| (token.clone(), json!({"user": c.muid(HOLDER), "task": tag, "karma": 3, "month": m, "week": "W1"})))
        .collect();
    let statuses = at_once(&c.t, "POST", &format!("{}/create/", super::KV), requests).await;
    assert!(statuses.iter().all(|s| *s == StatusCode::OK), "{statuses:?}");
    let codes: Vec<String> = sqlx::query_scalar("SELECT code FROM voucher_log WHERE created_by = ?")
        .bind(c.id(ADMIN))
        .fetch_all(c.pool())
        .await
        .unwrap();
    let distinct: std::collections::HashSet<&String> = codes.iter().collect();
    assert_eq!((codes.len(), distinct.len()), (6, 6));
    c.finish().await;
}
