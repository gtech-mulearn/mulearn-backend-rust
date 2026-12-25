//! Skills (`dashboard/skill/`): Django's own list paging with the sort
//! allowlist (W4-CAT-9), the cached dropdown dropped by a write, the
//! detail and task list, and the writes with their errors, audit rows,
//! the duplicate race (W4-CAT-6) and the in-use refusal (W4-CAT-4).

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{audits, drop_audits, drop_tasks, hidden_task, late_id, mark, skill_lock};
use crate::common::{TestApp, admin, at_once, someone, token};

const P: &str = "dashboard/skill";

/// Inserts a skill of the test's own; its id.
async fn insert(pool: &MySqlPool, by: &str, name: &str, code: &str, active: bool) -> String {
    let id = late_id();
    sqlx::query(
        "INSERT INTO skill (id, name, code, description, icon, is_active, created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, 'd', '', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(name)
    .bind(code)
    .bind(active)
    .bind(by)
    .bind(by)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Links task `task` to skill `skill`.
async fn link(pool: &MySqlPool, task: &str, skill: &str, by: &str) {
    sqlx::query(
        "INSERT INTO task_skill_link (id, task_id, skill_id, created_by, created_at) VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(task)
    .bind(skill)
    .bind(by)
    .execute(pool)
    .await
    .unwrap();
}

/// The skills `WHERE filter ORDER BY order` as `SkillSerializer` writes them.
async fn expected(pool: &MySqlPool, filter: &str, order: &str, bind: &str) -> Vec<Value> {
    type Row = (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<bool>,
        chrono::NaiveDateTime,
        chrono::NaiveDateTime,
    );
    let sql = format!(
        "SELECT id, name, code, description, icon, is_active, created_at, updated_at FROM skill WHERE {filter} ORDER BY {order}"
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(bind).fetch_all(pool).await.unwrap();
    rows.into_iter()
        .map(|(id, name, code, d, i, a, c, u)| {
            json!({"id": id, "name": name, "code": code, "description": d, "icon": i, "is_active": a,
                   "created_at": drf_datetime(c), "updated_at": drf_datetime(u)})
        })
        .collect()
}

/// Removes the marked skills, their links and audit rows.
async fn cleanup(pool: &MySqlPool, mark: &str) {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM skill WHERE name LIKE CONCAT(?, '%')")
        .bind(mark)
        .fetch_all(pool)
        .await
        .unwrap();
    drop_audits(pool, &ids).await;
    sqlx::query("DELETE FROM skill WHERE name LIKE CONCAT(?, '%')").bind(mark).execute(pool).await.unwrap();
}

#[tokio::test]
async fn reads_keep_djangos_shapes_and_sort_only_by_listed_fields() {
    let _lock = skill_lock().await;
    let Some(t) = TestApp::start().await else { return };
    let (pool, m) = (&t.pool, mark("sk"));
    let by = admin(pool).await;
    let tok = token(&someone(pool).await);
    let ids = [
        insert(pool, &by.id, &format!("{m}-b"), &format!("{}A", &m[3..]), true).await,
        insert(pool, &by.id, &format!("{m}-a"), &format!("{}C", &m[3..]), false).await,
        insert(pool, &by.id, &format!("{m}-c"), &format!("{}B", &m[3..]), true).await,
    ];
    let like = format!("%{m}%");
    let list = |q: &str| {
        let (path, tok, t) = (format!("{P}/?search={m}{q}"), tok.clone(), &t);
        async move { t.get(&path, Some(&tok)).await }
    };
    let res = list("").await;
    let want = expected(pool, "name LIKE ?", "name, id", &like).await;
    let pages = json!({"totalRecords": 3, "currentPage": 1, "perPage": 10, "totalPages": 1});
    assert_eq!(res.ok(), &json!({"skills": want, "pagination": pages}));
    // A listed key, descending, a page of two; then the second page.
    let res = list("&sortBy=code&isAsc=FALSE&perPage=2").await;
    let want = expected(pool, "name LIKE ?", "code DESC, id", &like).await;
    assert_eq!(res.ok()["skills"], json!(want[..2]));
    assert_eq!(res.ok()["pagination"], json!({"totalRecords": 3, "currentPage": 1, "perPage": 2, "totalPages": 2}));
    let res = list("&sortBy=code&isAsc=false&perPage=2&pageIndex=2").await;
    assert_eq!(res.ok()["skills"], json!(want[2..]));
    // Any other key sorts by name (W4-CAT-9); the page size is capped.
    let res = list("&sortBy=created_by__email&perPage=5000&pageIndex=x").await;
    assert_eq!(res.ok()["skills"], json!(expected(pool, "name LIKE ?", "name, id", &like).await));
    assert_eq!(res.ok()["pagination"]["perPage"], 1000);
    let res = list("&activeOnly=TRUE&pageIndex=9").await;
    assert_eq!(
        res.ok(),
        &json!({"skills": [], "pagination": {"totalRecords": 2, "currentPage": 9, "perPage": 10, "totalPages": 1}})
    );

    // The detail counts task links; the task list names the tasks.
    let task = hidden_task(pool, &by, &format!("{m}t"), None).await;
    link(pool, &task, &ids[0], &by.id).await;
    let one = expected(pool, "id = ?", "id", &ids[0]).await.remove(0);
    let mut detail = one.clone();
    detail["task_count"] = json!(1);
    assert_eq!(t.get(&format!("{P}/{}/", ids[0]), Some(&tok)).await.ok(), &detail);
    let tasks =
        json!([{"id": task, "title": format!("{m}t"), "hashtag": format!("{m}t"), "karma": 5, "active": false}]);
    let res = t.get(&format!("{P}/{}/tasks/", ids[0]), Some(&tok)).await;
    assert_eq!(res.ok(), &json!({"skill": one, "tasks": tasks, "task_count": 1}));
    for path in [format!("{P}/nope/"), format!("{P}/nope/tasks/")] {
        let res = t.get(&path, Some(&tok)).await;
        assert_eq!((res.status, res.json["statusCode"].clone()), (StatusCode::NOT_FOUND, json!(404)));
        assert_eq!(res.general(), Some("No Skill matches the given query."));
    }
    for path in [format!("{P}/"), format!("{P}/dropdown/"), format!("{P}/{}/", ids[0])] {
        assert_eq!(t.get(&path, None).await.json["statusCode"], 1000, "{path}");
    }
    drop_tasks(pool, &[task]).await;
    cleanup(pool, &m).await;
}

#[tokio::test]
async fn writes_check_fields_audit_and_drop_the_dropdown() {
    let _lock = skill_lock().await;
    let Some(t) = TestApp::start().await else { return };
    let (pool, m) = (&t.pool, mark("sw"));
    let by = admin(pool).await;
    let (admin_tok, plain) = (token(&by), token(&someone(pool).await));
    let res = t.json("POST", &format!("{P}/create/"), Some(&plain), &json!({"name": m, "code": "x"})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));
    let res = t.json("POST", &format!("{P}/create/"), Some(&admin_tok), &json!({"code": "x".repeat(21)})).await;
    res.assert_bad("Validation error");
    assert_eq!(
        res.response(),
        &json!({"name": ["This field is required."], "code": ["Ensure this field has no more than 20 characters."]})
    );

    // The dropdown is cached, then dropped by the create.
    let dropdown = || async { t.get(&format!("{P}/dropdown/"), Some(&plain)).await.ok().clone() };
    let before = dropdown().await;
    let code = format!("{}k", &m[3..]);
    let body = json!({"name": format!(" {m} "), "code": code, "is_active": true});
    let res = t.json("POST", &format!("{P}/create/"), Some(&admin_tok), &body).await;
    assert_eq!(res.general(), Some("Skill created successfully"), "{}", res.json);
    let made = res.ok()["id"].as_str().unwrap().to_owned();
    let stored = with_times(expected(pool, "id = ?", "id", &made).await.remove(0), res.ok());
    assert_eq!(res.ok(), &stored);
    assert_eq!(res.ok()["code"], code.to_uppercase());
    let (action, actor, old, new) = audits(pool, "skill", &made).await.remove(0);
    drop_audits(pool, std::slice::from_ref(&made)).await;
    let id = re_id(pool, &made).await;
    assert_eq!((action.as_str(), actor, old), ("SKILL_CREATE", by.id.clone(), Value::Null));
    assert_eq!(new, json!({"name": m, "code": code.to_uppercase(), "description": "", "icon": "", "is_active": true}));
    let after = dropdown().await;
    assert!(after.as_array().unwrap().iter().any(|o| o["name"] == json!(m)), "the new skill shows at once");
    assert_eq!(after.as_array().unwrap().len(), before.as_array().unwrap().len() + 1);

    // Taken name or code, in any case.
    let res = t
        .json("POST", &format!("{P}/create/"), Some(&admin_tok), &json!({"name": m.to_uppercase(), "code": "q"}))
        .await;
    res.assert_bad(&format!("Skill with name '{}' already exists", m.to_uppercase()));
    let other = format!("{m}-2");
    let res = t.json("POST", &format!("{P}/create/"), Some(&admin_tok), &json!({"name": other, "code": code})).await;
    res.assert_bad(&format!("Skill with code '{code}' already exists"));

    // An edit changes what it sends, audits only that, and shows in the dropdown.
    let res = t.json("PUT", &format!("{P}/{id}/"), Some(&admin_tok), &json!({"name": other, "icon": "i"})).await;
    assert_eq!(res.general(), Some("Skill updated successfully"));
    assert_eq!((res.ok()["name"].clone(), res.ok()["code"].clone()), (json!(other), json!(code.to_uppercase())));
    // The create's row went with the re-id; the edit's is the only one.
    let edit = audits(pool, "skill", &id).await.remove(0);
    assert_eq!(
        (edit.0.as_str(), edit.2, edit.3),
        ("SKILL_UPDATE", json!({"name": m, "icon": ""}), json!({"name": other, "icon": "i"}))
    );
    assert!(dropdown().await.as_array().unwrap().iter().any(|o| o["name"] == json!(other)));
    let res = t.json("PUT", &format!("{P}/{id}/"), Some(&admin_tok), &json!({"is_active": "no"})).await;
    assert_eq!(res.ok()["is_active"], false);
    assert!(!dropdown().await.as_array().unwrap().iter().any(|o| o["id"] == id), "an inactive skill leaves it");
    let res = t.json("PUT", &format!("{P}/{id}/"), Some(&admin_tok), &json!({"is_active": null})).await;
    assert_eq!(res.response(), &json!({"is_active": ["This field may not be null."]}));
    assert_eq!(t.json("PUT", &format!("{P}/nope/"), Some(&admin_tok), &json!({})).await.status, StatusCode::NOT_FOUND);
    cleanup(pool, &m).await;
}

#[tokio::test]
async fn a_skill_in_use_is_not_deleted_and_two_creates_at_once_clash_cleanly() {
    let _lock = skill_lock().await;
    let Some(t) = TestApp::start().await else { return };
    let (pool, m) = (&t.pool, mark("sd"));
    let by = admin(pool).await;
    let tok = token(&by);
    let id = insert(pool, &by.id, &m, &format!("{}D", &m[3..]), true).await;
    let task = hidden_task(pool, &by, &format!("{m}t"), None).await;
    link(pool, &task, &id, &by.id).await;
    let achievement = late_id();
    sqlx::query(
        "INSERT INTO achievement (id, name, description, type, tags, has_vc, created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, 'd', 'skill', '[]', 0, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&achievement)
    .bind(&m)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO achievement_rule (id, achievement_id, rule_type, conditions, version, is_active, created_by, created_at, updated_at)
         VALUES (UUID(), ?, 'skill', JSON_OBJECT('skill_id', ?), 1, 1, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&achievement)
    .bind(&id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    let delete = || async { t.json("DELETE", &format!("{P}/{id}/"), Some(&tok), &Value::Null).await };
    delete().await.assert_bad(
        "This skill is in use (tasks: 1, achievement rules: 1) and cannot be deleted. Deactivate it instead.",
    );
    sqlx::query("DELETE FROM achievement_rule WHERE achievement_id = ?")
        .bind(&achievement)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM achievement WHERE id = ?").bind(&achievement).execute(pool).await.unwrap();
    delete().await.assert_bad("This skill is in use (tasks: 1) and cannot be deleted. Deactivate it instead.");
    drop_tasks(pool, &[task]).await;
    let res = delete().await;
    assert_eq!(res.general(), Some(format!("Skill '{m}' deleted successfully").as_str()), "{}", res.json);
    let gone: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM skill WHERE id = ?").bind(&id).fetch_one(pool).await.unwrap();
    assert_eq!(gone, 0);
    let (action, _, old, new) = audits(pool, "skill", &id).await.remove(0);
    assert_eq!((action.as_str(), old["name"].clone(), new), ("SKILL_DELETE", json!(m), Value::Null));
    drop_audits(pool, std::slice::from_ref(&id)).await;
    assert_eq!(delete().await.status, StatusCode::NOT_FOUND);

    // Two creates of one name at once: one row, the other the taken answer.
    let name = format!("{m}-race");
    let body = |c: &str| json!({"name": name, "code": format!("{}{c}", &m[3..]), "is_active": false});
    let statuses =
        at_once(&t, "POST", &format!("{P}/create/"), vec![(tok.clone(), body("x")), (tok.clone(), body("y"))]).await;
    let mut statuses: Vec<u16> = statuses.iter().map(StatusCode::as_u16).collect();
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400]);
    let made: String =
        sqlx::query_scalar("SELECT id FROM skill WHERE name = ?").bind(&name).fetch_one(pool).await.unwrap();
    drop_audits(pool, std::slice::from_ref(&made)).await;
    cleanup(pool, &m).await;
}

/// The stored row with the answer's own timestamps: the answer shows
/// microseconds, the column whole seconds.
fn with_times(mut stored: Value, got: &Value) -> Value {
    for key in ["created_at", "updated_at"] {
        stored[key] = got[key].clone();
    }
    stored
}

/// Gives an API-made skill an id that sorts last (tests elsewhere take the
/// first skill by id); the new id.
async fn re_id(pool: &MySqlPool, id: &str) -> String {
    let late = late_id();
    sqlx::query("UPDATE skill SET id = ? WHERE id = ?").bind(&late).bind(id).execute(pool).await.unwrap();
    late
}
