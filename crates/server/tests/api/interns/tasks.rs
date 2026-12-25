//! The intern's tasks: mine, detail and submit, with the `output_link`
//! rule (F-Q5, W4-INT-3) and the stamped `updated_at`/`updated_by`
//! (W4-INT-15).

use serde_json::json;

use super::{Cast, I, start, task};

#[tokio::test]
async fn mine_lists_the_current_team_and_all_adds_earlier_ones() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "tka", 1).await;
    let team = cast.team(&t.pool, true).await;
    let old = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    let here = task(&t.pool, &cast, 0, Some(&team), "NOT_STARTED", false).await;
    let before = task(&t.pool, &cast, 0, None, "IN_PROGRESS", false).await;
    let there = task(&t.pool, &cast, 0, Some(&old), "COMPLETED", true).await;
    let ids = |v: &serde_json::Value| {
        let mut ids: Vec<String> =
            v["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect();
        ids.sort();
        ids
    };
    let mut want = vec![here.clone(), before.clone()];
    want.sort();
    assert_eq!(ids(t.get(&format!("{I}/tasks/mine/"), Some(cast.tok(0))).await.ok()), want);
    want.push(there.clone());
    want.sort();
    assert_eq!(ids(t.get(&format!("{I}/tasks/mine/?all=TRUE"), Some(cast.tok(0))).await.ok()), want);

    let detail = t.get(&format!("{I}/tasks/{there}/detail/"), Some(cast.tok(0))).await;
    let d = detail.ok();
    let keys: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "title",
            "description",
            "category",
            "hashtag",
            "complexity",
            "assigned_to",
            "assigned_to_name",
            "status",
            "deadline",
            "remark",
            "team",
            "karma_awarded",
            "output_link",
            "is_verified",
            "verified_by",
            "created_by",
            "created_by_name",
            "created_at",
            "updated_at"
        ]
    );
    assert_eq!(
        (d["is_verified"].clone(), d["team"]["id"].clone(), d["assigned_to_name"].clone()),
        (json!(true), json!(old), json!(cast.name(0)))
    );
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn submit_checks_status_and_link_then_stamps_the_row() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "tkb", 2).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    cast.join(&t.pool, &core, 1, &team, false).await;
    let open = task(&t.pool, &cast, 0, Some(&team), "IN_PROGRESS", false).await;
    let done = task(&t.pool, &cast, 0, Some(&team), "COMPLETED", true).await;
    let path = format!("{I}/tasks/{open}/");
    let patch = |body: serde_json::Value, i: usize| {
        let t = &t;
        let path = path.clone();
        let tok = cast.tokens[i].clone();
        async move { t.json("PATCH", &path, Some(&tok), &body).await }
    };

    patch(json!({}), 0).await.assert_bad("At least one of status or output_link is required.");
    patch(json!({"status": "OVERDUE"}), 0).await.assert_bad(
        "Invalid status 'OVERDUE'. Valid values: ['IN_PROGRESS', 'COMPLETED', 'ON_HOLD', 'WAITING_FOR_REVIEW']",
    );
    patch(json!({"status": "COMPLETED"}), 0)
        .await
        .assert_bad("output_link is required when marking a task as COMPLETED.");
    for link in [
        json!("javascript:alert(1)"),
        json!("ftp://x.org/a"),
        json!(format!("https://x.org/{}", "a".repeat(490))),
        json!(7),
    ] {
        patch(json!({"output_link": link}), 0).await.assert_bad(interns::tasks::BAD_LINK);
    }
    patch(json!({"status": "WAITING_FOR_REVIEW"}), 1).await.assert_bad("Task not found.");
    let res = t
        .json("PATCH", &format!("{I}/tasks/{done}/submit/"), Some(cast.tok(0)), &json!({"status": "IN_PROGRESS"}))
        .await;
    res.assert_bad("Task is already verified and cannot be modified.");

    let res = patch(json!({"status": "COMPLETED", "output_link": "https://github.com/x/pull/1"}), 0).await;
    assert_eq!(res.general(), Some("Task status updated successfully."), "{}", res.json);
    let (status, link, by, fresh): (String, Option<String>, String, bool) = sqlx::query_as(
        "SELECT status, output_link, updated_by, updated_at > created_at - INTERVAL 1 SECOND FROM intern_task WHERE id = ?",
    )
    .bind(&open)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), link.as_deref(), by.as_str(), fresh),
        ("COMPLETED", Some("https://github.com/x/pull/1"), cast.id(0), true)
    );
    let (old, new): (String, String) = sqlx::query_as(
        "SELECT CAST(old_data AS CHAR), CAST(new_data AS CHAR) FROM system_action_log
         WHERE entity_id = ? AND action_type = 'INTERN_TASK_UPDATE' AND actor_user_id = ?",
    )
    .bind(&open)
    .bind(cast.id(0))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let parse = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
    assert_eq!(parse(&old), json!({"status": "IN_PROGRESS", "output_link": null}));
    assert_eq!(parse(&new), json!({"status": "COMPLETED", "output_link": "https://github.com/x/pull/1"}));
    // A blank link clears it; the stored one already satisfies COMPLETED.
    patch(json!({"status": "COMPLETED", "output_link": ""}), 0).await.ok();
    // Former members cannot submit.
    cast.status(&t.pool, 0, "INACTIVE").await;
    patch(json!({"status": "ON_HOLD"}), 0).await.assert_bad("Not an active intern.");
    cast.finish(&t.pool).await;
}
