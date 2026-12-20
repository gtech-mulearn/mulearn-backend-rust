//! The public task list: its three sections, the campus rule in each
//! (W2-TSK-11), the IG preview, event visibility, `completed` and the
//! refusal of a bad token (W2-TSK-12).

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{Staff, UNSTAFFED, cleanup, insert_task};
use crate::common::{pick, token};

const MARK: &str = "#w2-pub-";
/// An intern's task by hashtag (outside `MARK`, so removed on its own).
const INTERN_TAG: &str = "#intern-w2-pub";
const LIST: &str = "dashboard/task/list/";
/// The prefix of the ids of the links and log rows this test adds.
const ROW: &str = "w2-pub-";
/// The learner already has a verified organisation and a learner IG, so the
/// links this test adds move them into or out of no other test's pick.
const LINKED: &str = "EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id AND l.verified = 1)
    AND EXISTS (SELECT 1 FROM user_ig_link g WHERE g.user_id = u.id AND g.assignment_type = 'LEARNER' AND g.is_active = 1)";

/// The single value `sql` selects with `arg` bound.
async fn scalar(pool: &MySqlPool, sql: &str, arg: &str) -> String {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).bind(arg).fetch_one(pool).await.unwrap()
}

async fn tidy(pool: &MySqlPool) {
    for table in ["user_organization_link", "user_ig_link", "karma_activity_log", "user_role_link"] {
        let sql = format!("DELETE FROM {table} WHERE id LIKE CONCAT(?, '%')");
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(ROW).execute(pool).await.unwrap();
    }
    sqlx::query("DELETE FROM task_list WHERE hashtag = ?").bind(INTERN_TAG).execute(pool).await.unwrap();
    cleanup(pool, MARK).await;
}

/// A live task with these links.
async fn live(pool: &MySqlPool, tag: &str, by: &str, ig: Option<&str>, org: Option<&str>, event: Option<&str>) {
    let id = insert_task(pool, tag, by, by, "approved").await;
    sqlx::query("UPDATE task_list SET active = 1, ig_id = ?, org_id = ?, event_id = ? WHERE id = ?")
        .bind(ig)
        .bind(org)
        .bind(event)
        .bind(&id)
        .execute(pool)
        .await
        .unwrap();
}

/// Each section's test tasks, by hashtag suffix (sorted).
fn sections(res: &Value) -> [Vec<String>; 3] {
    ["start_journey", "become_expert", "events"].map(|key| {
        let mut tags: Vec<String> = res["response"][key]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["hashtag"].as_str())
            .filter(|h| h.starts_with(MARK) || *h == INTERN_TAG)
            .map(|h| h.trim_start_matches(MARK).to_owned())
            .collect();
        tags.sort();
        tags
    })
}

fn find<'a>(res: &'a Value, key: &str, tag: &str) -> &'a Value {
    let tag = format!("{MARK}{tag}");
    res["response"][key].as_array().unwrap().iter().find(|t| t["hashtag"] == tag.as_str()).unwrap()
}

/// Adds a link or log row with a test id.
async fn add(pool: &MySqlPool, sql: &str, id: &str, binds: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).bind(format!("{ROW}{id}"));
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

/// The test's tasks, one per case; returns the campus and IG they use.
async fn seed_tasks(pool: &MySqlPool, learner: &str, admin: &str, intern: &str) -> (String, String) {
    let college = scalar(
        pool,
        "SELECT id FROM organization WHERE org_type = 'College'
         AND id NOT IN (SELECT org_id FROM user_organization_link WHERE user_id = ?) ORDER BY id LIMIT 1",
        learner,
    )
    .await;
    let ig_event = scalar(
        pool,
        "SELECT id FROM events WHERE scope = 'ig' AND status = 'published' AND deleted_at IS NULL
         AND scope_ig_id NOT IN (SELECT ig_id FROM user_ig_link WHERE user_id = ?) ORDER BY id LIMIT 1",
        learner,
    )
    .await;
    let ig = scalar(pool, "SELECT scope_ig_id FROM events WHERE id = ?", &ig_event).await;
    let live_event =
        "SELECT id FROM events WHERE scope = 'global' AND status = ? AND deleted_at IS NULL ORDER BY id LIMIT 1";
    let global = scalar(pool, live_event, "published").await;
    let draft = scalar(pool, live_event, "draft").await;
    for (tag, ig, org, event) in [
        ("start", None, None, None),
        ("campus", None, Some(college.as_str()), None),
        ("ig", Some(ig.as_str()), None, None),
        ("igcampus", Some(ig.as_str()), Some(college.as_str()), None),
        ("ev", None, None, Some(global.as_str())),
        ("evdraft", None, None, Some(draft.as_str())),
        ("evig", None, None, Some(ig_event.as_str())),
        ("igev", Some(ig.as_str()), None, Some(global.as_str())),
    ] {
        live(pool, &format!("{MARK}{tag}"), admin, ig, org, event).await;
    }
    live(pool, INTERN_TAG, admin, None, None, None).await;
    live(pool, &format!("{MARK}internrole"), intern, None, None, None).await;
    add(
        pool,
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active)
         SELECT ?, ?, id, 1, ?, UTC_TIMESTAMP(), 1 FROM role WHERE title = 'Intern'",
        "intern",
        &[intern, intern],
    )
    .await;
    (college, ig)
}

#[tokio::test]
async fn the_public_list_shows_what_each_caller_may_see() {
    let Some(s) = Staff::start(10).await else { return };
    let pool = &s.t.pool;
    let learner_fx = pick(pool, &format!("{UNSTAFFED} AND {LINKED}"), 7).await;
    let (learner, learner_token) = (&learner_fx.id, token(&learner_fx));
    let intern = pick(pool, UNSTAFFED, 11).await;
    tidy(pool).await;
    let (college, ig) = seed_tasks(pool, learner, &s.admin.id, &intern.id).await;
    let off = insert_task(pool, &format!("{MARK}off"), &s.admin.id, &s.admin.id, "approved").await;
    sqlx::query("UPDATE task_list SET ig_id = NULL WHERE id = ?").bind(&off).execute(pool).await.unwrap();

    let res = s.t.json("GET", LIST, None, &json!({})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    assert_eq!(sections(&res.json), [vec!["start"], vec![], vec!["ev", "igev"]], "anonymous");
    let res = s.t.json("GET", &format!("{LIST}?ig_id={ig}"), None, &json!({})).await;
    assert_eq!(sections(&res.json)[1], ["ig"], "a preview keeps the campus rule (W2-TSK-11)");
    let res = s.t.json("GET", LIST, Some("bad"), &json!({})).await;
    assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)), "W2-TSK-12");

    let res = s.t.json("GET", LIST, Some(&learner_token), &json!({})).await;
    assert_eq!(
        sections(&res.json),
        [vec!["start"], vec![], vec!["ev", "igev"]],
        "a learner of neither the campus nor the IG"
    );
    add(
        pool,
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
         VALUES (?, ?, ?, 1, ?, UTC_TIMESTAMP())",
        "org",
        &[learner, &college, learner],
    )
    .await;
    add(
        pool,
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
         VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), 'LEARNER', 1)",
        "ig",
        &[learner, &ig, learner],
    )
    .await;
    let done = scalar(pool, "SELECT id FROM task_list WHERE hashtag = ?", &format!("{MARK}start")).await;
    add(
        pool,
        "INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, mentor_review_status,
                                         updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, 0, ?, 1, 'PENDING', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        "karma",
        &[learner, &done, learner, learner],
    )
    .await;
    let res = s.t.json("GET", LIST, Some(&learner_token), &json!({})).await;
    assert_eq!(
        sections(&res.json),
        [vec!["campus", "start"], vec!["ig", "igcampus"], vec!["ev", "evig", "igev"]],
        "a member of the campus and the IG"
    );
    let start = find(&res.json, "start_journey", "start");
    assert_eq!(start.as_object().map(serde_json::Map::len), Some(15));
    assert_eq!(
        (&start["completed"], &find(&res.json, "start_journey", "campus")["completed"]),
        (&json!(true), &json!(false))
    );
    tidy(pool).await;
}
