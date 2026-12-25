//! Company tasks (owner ruling Q1): managers submit, active mentors draft
//! and edit their own drafts, inactive mentors get nothing; the caps, the
//! two edit forms, the soft delete (W4-COM-34), and karma through
//! `tasks::karma` only.

use axum::http::StatusCode;
use companies::actor::MENTOR_INACTIVE;
use companies::company_tasks::write::{DELETE, EDIT, NO_SUBMIT};
use companies::company_tasks::{NO_LIST, NOT_FOUND};
use companies::staff::NO_PROFILE;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::kit::{general, task};
use super::{C, Crew, anonymous, coded, column, company, link, mark, mentor};
use crate::common::{TestApp, adding_accounts};

const OWNER: usize = 0;
const CO: usize = 1;
const MENTOR: usize = 2;
const IDLE: usize = 3;
const STRANGER: usize = 4;
const MENTOR2: usize = 5;
const A: usize = 6;

/// A create body for hashtag `tag`.
fn body(tag: &str, kind: &str) -> Value {
    json!({"hashtag": tag, "title": "Ship a demo", "karma": 25, "description": "Record it", "type": kind})
}

/// The id of the task with hashtag `tag`.
async fn by_tag(pool: &MySqlPool, tag: &str) -> String {
    sqlx::query_scalar("SELECT id FROM task_list WHERE hashtag = ?").bind(tag).fetch_one(pool).await.unwrap()
}

/// The `(approval_status, active, is_deleted)` of task `id`.
async fn status(pool: &MySqlPool, id: &str) -> (String, bool, bool) {
    sqlx::query_as("SELECT approval_status, active <> 0, is_deleted <> 0 FROM task_list WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Asserts the PATCH form's 400 with these field errors.
#[track_caller]
fn invalid(res: &crate::common::Res, errors: &Value) {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(res.general(), Some("Invalid task submission data."), "{}", res.json);
    assert_eq!(res.json["message"]["error_code"], "VALIDATION_ERROR", "{}", res.json);
    assert_eq!(&res.json["message"]["errors"], errors, "{}", res.json);
}

#[tokio::test]
async fn managers_submit_and_mentors_draft_under_caps() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "tks", 6).await;
    let u = &crew.users;
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &mark("tks")).await;
    let (rival, _) = company(&t.pool, &u[STRANGER], "pending", &mark("tks")).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[MENTOR], &org, true).await;
    mentor(&t.pool, &u[IDLE], &org, false).await;
    mentor(&t.pool, &u[MENTOR2], &org, true).await;
    let kind = general(&t.pool).await;
    let path = format!("{C}/tasks/");
    let tok = Some(crew.tok(OWNER));
    let tag = format!("#{}", mark("t"));

    coded(&t.json("POST", &path, Some(crew.tok(IDLE)), &body(&tag, &kind)).await, 403, MENTOR_INACTIVE);
    coded(&t.json("POST", &path, Some(crew.tok(STRANGER)), &body(&tag, &kind)).await, 403, NO_SUBMIT);
    anonymous(&t.json("POST", &path, None, &body(&tag, &kind)).await);
    let res = t.json("POST", &path, tok, &json!({})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    for key in ["hashtag", "title", "type"] {
        assert_eq!(res.json["message"][key], json!(["This field is required."]), "{key}: {}", res.json);
    }
    let mut zero = body(&tag, &kind);
    zero["karma"] = json!(0);
    let res = t.json("POST", &path, tok, &zero).await;
    assert!(res.json["message"]["karma"].is_array(), "{}", res.json);

    let res = t.json("POST", &path, tok, &body(&tag, &kind)).await;
    assert_eq!(res.general(), Some("Task submitted for approval."), "{}", res.json);
    let submitted = by_tag(&t.pool, &tag).await;
    assert_eq!(status(&t.pool, &submitted).await, ("pending".into(), false, false));
    assert_eq!(column(&t.pool, "task_list", "submitted_by_company_id", &submitted).await, Some(cid.clone()));
    let res = t.json("POST", &path, Some(crew.tok(CO)), &body(&tag, &kind)).await;
    assert_eq!(res.json["message"]["hashtag"], json!(["A task with this hashtag already exists."]), "{}", res.json);

    let draft_tag = format!("#{}", mark("d"));
    let res = t.json("POST", &path, Some(crew.tok(MENTOR)), &body(&draft_tag, &kind)).await;
    assert_eq!(res.general(), Some("Task saved as a draft."), "{}", res.json);
    let draft = by_tag(&t.pool, &draft_tag).await;
    assert_eq!(status(&t.pool, &draft).await, ("draft".into(), false, false));

    let res = t.get(&path, Some(crew.tok(MENTOR))).await;
    assert_eq!(res.ok()["pagination"]["count"], 2, "{}", res.json);
    let res = t.get(&format!("{path}?approval_status=draft"), Some(crew.tok(CO))).await;
    assert_eq!(res.ok()["data"][0]["id"], draft.as_str());
    assert_eq!(res.ok()["pagination"]["count"], 1);
    let res = t.get(&format!("{path}{draft}/"), tok).await;
    let item = res.ok();
    let keys: Vec<&String> = item.as_object().unwrap().keys().collect();
    let want = [
        "id",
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
        "bonus_karma",
        "bonus_time",
        "approval_status",
        "rejection_reason",
        "reviewed_at",
        "requested_by_name",
        "requested_at",
        "skills",
        "created_at",
        "updated_at",
    ];
    assert_eq!(keys, want);
    assert_eq!(
        (&item["hashtag"], &item["karma"], &item["type"], &item["active"], &item["skills"]),
        (&json!(draft_tag), &json!(25), &json!("General"), &json!(false), &json!([]))
    );
    assert_eq!(item["requested_by_name"], "Throwaway");
    coded(&t.get(&path, Some(crew.tok(STRANGER))).await, 403, NO_LIST);
    coded(&t.get(&path, Some(crew.tok(IDLE))).await, 403, MENTOR_INACTIVE);
    coded(&t.get(&format!("{path}{draft}/"), Some(crew.tok(STRANGER))).await, 403, NO_PROFILE);
    coded(&t.get(&format!("{path}missing/"), tok).await, 404, NOT_FOUND);
    let foreign = task(&t.pool, &rival, &u[STRANGER], "pending", None).await;
    coded(&t.get(&format!("{path}{foreign}/"), tok).await, 404, NOT_FOUND);

    for _ in 0..4 {
        task(&t.pool, &cid, &u[OWNER], "pending", None).await;
        task(&t.pool, &cid, &u[MENTOR], "draft", None).await;
    }
    let waiting = "You already have 5 pending/changes-requested tasks. Resolve those before submitting more.";
    coded(&t.json("POST", &path, tok, &body(&format!("#{}", mark("c")), &kind)).await, 429, waiting);
    let drafts = "You already have 5 draft tasks. Resolve those before drafting more.";
    coded(&t.json("POST", &path, Some(crew.tok(MENTOR)), &body(&format!("#{}", mark("c")), &kind)).await, 429, drafts);
    let res = t.json("POST", &path, Some(crew.tok(MENTOR2)), &body(&format!("#{}", mark("c")), &kind)).await;
    assert_eq!(res.general(), Some("Task saved as a draft."), "{}", res.json);
    coded(&t.json("PATCH", &format!("{path}{draft}/"), tok, &json!({})).await, 429, waiting);
    assert_eq!(status(&t.pool, &draft).await, ("draft".into(), false, false), "a refused submit keeps the draft");
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn edits_follow_the_patch_and_put_forms() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "tke", 6).await;
    let u = &crew.users;
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &mark("tke")).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[MENTOR], &org, true).await;
    mentor(&t.pool, &u[IDLE], &org, false).await;
    mentor(&t.pool, &u[MENTOR2], &org, true).await;
    let draft = task(&t.pool, &cid, &u[MENTOR], "draft", None).await;
    let pending = task(&t.pool, &cid, &u[OWNER], "pending", None).await;
    let live = task(&t.pool, &cid, &u[OWNER], "approved", None).await;
    let other = task(&t.pool, &cid, &u[OWNER], "approved", None).await;
    let taken = column(&t.pool, "task_list", "hashtag", &pending).await.unwrap();
    let one = |id: &str| format!("{C}/tasks/{id}/");
    let edit = |who: usize, method: &'static str, id: &str, body: Value| {
        let (t, path, tok) = (&t, one(id), crew.tok(who).to_owned());
        async move { t.json(method, &path, Some(&tok), &body).await }
    };

    for who in [MENTOR2, STRANGER] {
        coded(&edit(who, "PATCH", &draft, json!({"title": "Mine"})).await, 403, EDIT);
    }
    coded(&edit(IDLE, "PATCH", &draft, json!({"title": "Mine"})).await, 403, MENTOR_INACTIVE);
    coded(&edit(MENTOR, "PATCH", &pending, json!({"title": "Mine"})).await, 403, EDIT);
    coded(&edit(MENTOR, "PUT", &live, json!({"title": "Mine"})).await, 403, EDIT);
    let res = edit(MENTOR, "PATCH", &draft, json!({"title": "Better draft"})).await;
    assert_eq!(res.general(), Some("Draft task updated successfully."));
    assert_eq!(res.ok()["approval_status"], "draft");
    assert_eq!(res.ok()["title"], "Better draft");
    let res = edit(MENTOR, "PUT", &draft, json!({"karma": 40})).await;
    assert_eq!(res.general(), Some("Draft task updated successfully."));
    assert_eq!(column(&t.pool, "task_list", "karma", &draft).await.as_deref(), Some("40"));

    for (body, errors) in [
        (json!({"karma": 0}), json!({"karma": ["Ensure this value is greater than or equal to 1."]})),
        (json!({"hashtag": "nohash"}), json!({"hashtag": ["hashtag must start with '#'"]})),
        (json!({"hashtag": taken}), json!({"hashtag": [format!("A task with hashtag '{taken}' already exists.")]})),
        (json!({"ig_id": "missing"}), json!({"ig_id": ["Interest Group with id 'missing' does not exist."]})),
        (json!({"type_id": "missing"}), json!({"type_id": ["TaskType with id 'missing' does not exist."]})),
        (
            json!({"skill_ids": ["missing"]}),
            json!({"skill_ids": ["The following skill IDs are invalid or inactive: missing"]}),
        ),
    ] {
        invalid(&edit(CO, "PATCH", &live, body).await, &errors);
    }
    let res = edit(CO, "PATCH", &live, json!({"title": "Renamed", "karma": 30, "level_id": "missing"})).await;
    assert_eq!(res.general(), Some("Task updated successfully and submitted for admin review."));
    let item = res.ok();
    assert_eq!((&item["title"], &item["karma"], &item["level"]), (&json!("Renamed"), &json!(30), &json!(null)));
    assert_eq!((&item["approval_status"], &item["active"]), (&json!("pending"), &json!(false)));
    assert_eq!(status(&t.pool, &live).await, ("pending".into(), false, false));

    let res = edit(OWNER, "PUT", &other, json!({"title": "Put title", "hashtag": taken})).await;
    assert_eq!(res.json["message"]["hashtag"], json!(["A task with this hashtag already exists."]), "{}", res.json);
    let res = edit(OWNER, "PUT", &other, json!({"title": "Put title"})).await;
    assert_eq!(res.general(), Some("Task updated and re-submitted for approval."));
    assert_eq!(res.ok(), &json!({}));
    assert_eq!(status(&t.pool, &other).await, ("pending".into(), false, false));
    let res = edit(OWNER, "PATCH", &draft, json!({})).await;
    assert_eq!(res.general(), Some("Task updated successfully and submitted for admin review."));
    assert_eq!(status(&t.pool, &draft).await, ("pending".into(), false, false));
    coded(&edit(OWNER, "PATCH", "missing", json!({})).await, 404, NOT_FOUND);

    for who in [MENTOR, STRANGER] {
        coded(&edit(who, "DELETE", &pending, json!({})).await, 403, DELETE);
    }
    coded(&edit(IDLE, "DELETE", &pending, json!({})).await, 403, DELETE);
    let res = edit(CO, "DELETE", &pending, json!({})).await;
    assert_eq!(res.general(), Some("Task deleted successfully."));
    assert_eq!(res.ok()["task_id"], pending.as_str());
    assert!(res.ok()["deleted_at"].as_str().unwrap().ends_with('Z'), "{}", res.json);
    assert_eq!(status(&t.pool, &pending).await, ("pending".into(), false, true));
    coded(&edit(OWNER, "DELETE", &pending, json!({})).await, 404, NOT_FOUND);
    coded(&t.get(&one(&pending), Some(crew.tok(OWNER))).await, 404, NOT_FOUND);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn karma_on_company_tasks_goes_through_task_karma() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "tkk", 7).await;
    let u = &crew.users;
    company(&t.pool, &u[OWNER], "verified", &mark("tkk")).await;
    let kind = general(&t.pool).await;
    let tag = format!("#{}", mark("k"));
    let tok = Some(crew.tok(OWNER));
    let res = t.json("POST", &format!("{C}/tasks/"), tok, &body(&tag, &kind)).await;
    assert_eq!(res.general(), Some("Task submitted for approval."));
    let id = by_tag(&t.pool, &tag).await;
    sqlx::query("UPDATE task_list SET approval_status = 'approved', active = 1 WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let award = |user: usize| {
        let (pool, tag, by, user) = (t.pool.clone(), tag.clone(), crew.id(OWNER).to_owned(), crew.id(user).to_owned());
        async move {
            let mut tx = pool.begin().await.unwrap();
            let grant = tasks::karma::Grant::new(&tag, &by);
            let rows = tasks::karma::award(&mut tx, None, &grant, &[user.as_str()]).await.unwrap();
            tx.commit().await.unwrap();
            rows.len()
        }
    };
    assert_eq!(award(A).await, 1);
    assert_eq!(award(A).await, 0, "one award per user and task");
    let wallet: i64 = sqlx::query_scalar("SELECT CAST(karma AS SIGNED) FROM wallet WHERE user_id = ?")
        .bind(crew.id(A))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(wallet, 25);

    let res = t.get(&format!("{C}/analytics/tasks/"), tok).await;
    let figures = res.ok();
    assert_eq!((&figures["total_completions"], &figures["karma_distributed"]), (&json!(1), &json!(25)));
    assert_eq!(figures["completion_rate"], "100.00%");
    let res = t.get(&format!("{C}/impact-report/"), tok).await;
    assert_eq!(res.ok()["reach"]["task_completers"], 1);
    assert_eq!(res.ok()["outcome_signal"]["karma_distributed"], 25);
    let res = t.json("DELETE", &format!("{C}/tasks/{id}/"), tok, &json!({})).await;
    assert_eq!(res.general(), Some("Task deleted successfully."));
    assert_eq!(award(STRANGER).await, 0, "a deleted task takes no karma (W4-COM-34)");
    assert_eq!(status(&t.pool, &id).await, ("approved".into(), false, true));
    crew.drop(&t.pool).await;
}
