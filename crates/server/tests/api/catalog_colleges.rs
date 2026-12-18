//! The college list (`dashboard/college/`): every figure against SQL written
//! per college, duplicates counted once, order, search, paging and the
//! one-college route.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::TestApp;

/// One college and its figures, as the test's own SQL counts them.
#[derive(sqlx::FromRow)]
struct Expected {
    id: String,
    level: i32,
    org: String,
    members: i64,
    new_members: i64,
    karma: i64,
    new_karma: i64,
    circles: i64,
    new_circles: i64,
    alumni: i64,
}

/// Every college with its figures, by id, from one correlated query per
/// figure (Django's per-row meaning: karma of `user IN (verified members)`).
async fn expected(pool: &MySqlPool) -> Vec<Value> {
    let rows: Vec<Expected> = sqlx::query_as(
        "SELECT c.id, c.level, o.title AS org,
            (SELECT COUNT(DISTINCT l.user_id) FROM user_organization_link l WHERE l.org_id = c.org_id AND l.verified = 1) AS members,
            (SELECT COUNT(DISTINCT l.user_id) FROM user_organization_link l WHERE l.org_id = c.org_id AND l.verified = 1
                AND l.created_at >= UTC_TIMESTAMP() - INTERVAL 30 DAY) AS new_members,
            (SELECT CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) FROM karma_activity_log k WHERE k.appraiser_approved = 1
                AND k.user_id IN (SELECT l.user_id FROM user_organization_link l WHERE l.org_id = c.org_id AND l.verified = 1)) AS karma,
            (SELECT CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) FROM karma_activity_log k WHERE k.appraiser_approved = 1
                AND k.created_at >= UTC_TIMESTAMP() - INTERVAL 30 DAY
                AND k.user_id IN (SELECT l.user_id FROM user_organization_link l WHERE l.org_id = c.org_id AND l.verified = 1))
                AS new_karma,
            (SELECT COUNT(*) FROM learning_circle lc WHERE lc.org_id = c.org_id) AS circles,
            (SELECT COUNT(*) FROM learning_circle lc WHERE lc.org_id = c.org_id
                AND lc.created_at >= UTC_TIMESTAMP() - INTERVAL 30 DAY) AS new_circles,
            (SELECT COUNT(*) FROM user_organization_link l WHERE l.org_id = c.org_id AND l.verified = 1 AND l.is_alumni = 1
                AND l.user_id IN (SELECT rl.user_id FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                                  WHERE r.title = 'Student')) AS alumni
         FROM college c JOIN organization o ON o.id = c.org_id ORDER BY c.id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|e| {
            let pct = if e.karma == 0 { json!(0) } else { json!(e.new_karma as f64 / e.karma as f64 * 100.0) };
            json!({
                "id": e.id, "level": e.level, "org": e.org,
                "number_of_members": {"member_count": e.members, "no_of_members_increased": e.new_members},
                "total_karma": {"total_karma_gained": e.karma, "total_karma_increased": e.new_karma, "increased_percentage": pct},
                "no_of_lc": {"lc_count": e.circles, "no_of_lc_increased": e.new_circles},
                "no_of_alumni": e.alumni,
            })
        })
        .collect()
}

fn ids(data: &Value) -> Vec<String> {
    data.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_owned()).collect()
}

async fn ordered(pool: &MySqlPool, sql: &str) -> Vec<String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).fetch_all(pool).await.unwrap()
}

/// The colleges the change-college tests write memberships to (the first two
/// college organisations), left out where figures are compared exactly.
async fn busy(pool: &MySqlPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT c.id FROM college c WHERE c.org_id IN
            (SELECT id FROM (SELECT id FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 2) first_two)",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn every_college_with_its_figures() {
    let Some(t) = TestApp::start().await else { return };
    let busy = busy(&t.pool).await;
    let quiet = |all: Vec<Value>| -> Vec<Value> {
        all.into_iter().filter(|c| !busy.iter().any(|id| c["id"] == id.as_str())).collect()
    };
    let (res, data) = crate::common::settled(
        || async { quiet(expected(&t.pool).await) },
        || async {
            let res = t.get("dashboard/college/?perPage=1000", None).await;
            let data = quiet(res.ok()["data"].as_array().unwrap().clone());
            (res, data)
        },
    )
    .await;
    let body = res.ok();
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(body), ["data", "pagination"]);
    assert_eq!(keys(&data[0]), ["id", "level", "org", "number_of_members", "total_karma", "no_of_lc", "no_of_alumni"]);
    assert_eq!(keys(&data[0]["number_of_members"]), ["member_count", "no_of_members_increased"]);
    assert_eq!(keys(&data[0]["total_karma"]), ["total_karma_gained", "total_karma_increased", "increased_percentage"]);
    assert_eq!(keys(&data[0]["no_of_lc"]), ["lc_count", "no_of_lc_increased"]);
    let count = body["data"].as_array().unwrap().len();
    assert_eq!(count, data.len() + busy.len());
    assert_eq!(
        body["pagination"],
        json!({"count": count, "totalPages": 1, "isNext": false, "isPrev": false, "nextPage": null})
    );
    // The seed exercises every figure, the recent parts and the 2-college members.
    for key in [
        "/number_of_members/no_of_members_increased",
        "/total_karma/total_karma_increased",
        "/no_of_lc/no_of_lc_increased",
        "/no_of_alumni",
    ] {
        assert!(data.iter().any(|c| c.pointer(key).and_then(Value::as_i64) > Some(0)), "{key}");
    }
}

/// The rows [`duplicates_count_once`] writes, by id, so a failed run's go too.
const DUPLICATE_LINK: &str = "w1-colleges-duplicate-link";
const DUPLICATE_ROLE: &str = "w1-colleges-duplicate-role";

async fn remove_duplicates(pool: &MySqlPool) {
    for sql in ["DELETE FROM user_organization_link WHERE id = ?", "DELETE FROM user_role_link WHERE id = ?"] {
        let id = if sql.contains("organization") { DUPLICATE_LINK } else { DUPLICATE_ROLE };
        sqlx::query(sql).bind(id).execute(pool).await.unwrap();
    }
}

/// A second verified membership of the same member (members, karma) and a
/// second Student role of an alumnus (W1-B46) change no figure.
#[tokio::test]
async fn duplicates_count_once() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    remove_duplicates(pool).await;
    // A verified alumnus with approved karma and a Student role, at a college
    // the change-college tests leave alone (they use the first two).
    let (user, org, college): (String, String, String) = sqlx::query_as(
        "SELECT l.user_id, l.org_id, c.id FROM user_organization_link l JOIN college c ON c.org_id = l.org_id
         WHERE l.verified = 1 AND l.is_alumni = 1
           AND l.org_id NOT IN (SELECT id FROM (SELECT id FROM organization WHERE org_type = 'College'
                                                ORDER BY id LIMIT 2) first_two)
           AND EXISTS (SELECT 1 FROM karma_activity_log k WHERE k.user_id = l.user_id AND k.appraiser_approved = 1)
           AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                       WHERE rl.user_id = l.user_id AND r.title = 'Student')
         ORDER BY l.user_id LIMIT 1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let path = format!("dashboard/college/{college}/");
    let before = t.get(&path, None).await.ok()["data"].clone();
    assert!(before.pointer("/0/total_karma/total_karma_gained").and_then(Value::as_i64) > Some(0));
    assert!(before.pointer("/0/no_of_alumni").and_then(Value::as_i64) > Some(0));
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, is_alumni, created_by, created_at)
         VALUES (?, ?, ?, 1, 0, ?, UTC_TIMESTAMP() - INTERVAL 400 DAY)",
    )
    .bind(DUPLICATE_LINK)
    .bind(&user)
    .bind(&org)
    .bind(&user)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at)
         SELECT ?, ?, r.id, 1, ?, UTC_TIMESTAMP() FROM role r WHERE r.title = 'Student' LIMIT 1",
    )
    .bind(DUPLICATE_ROLE)
    .bind(&user)
    .bind(&user)
    .execute(pool)
    .await
    .unwrap();
    let after = t.get(&path, None).await.ok()["data"].clone();
    remove_duplicates(pool).await;
    assert_eq!(after, before, "a second membership or Student role adds nothing");
}

#[tokio::test]
async fn order_search_and_pages() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let by_id = ordered(pool, "SELECT c.id FROM college c ORDER BY c.id").await;
    let by_name =
        ordered(pool, "SELECT c.id FROM college c JOIN organization o ON o.id = c.org_id ORDER BY o.title, c.id").await;
    let by_name_desc =
        ordered(pool, "SELECT c.id FROM college c JOIN organization o ON o.id = c.org_id ORDER BY o.title DESC, c.id")
            .await;
    let list = |q: &str| format!("dashboard/college/?perPage=1000&{q}");
    assert_eq!(ids(&t.get(&list(""), None).await.ok()["data"]), by_id);
    assert_eq!(ids(&t.get(&list("sortBy=org"), None).await.ok()["data"]), by_name);
    assert_eq!(ids(&t.get(&list("sortBy=-org"), None).await.ok()["data"]), by_name_desc);
    assert_eq!(ids(&t.get(&list("sortBy=level"), None).await.ok()["data"]), by_id, "unknown keys keep the id order");

    // Search: part of a name, in another case.
    let title: String = sqlx::query_scalar(
        "SELECT o.title FROM college c JOIN organization o ON o.id = c.org_id ORDER BY c.id LIMIT 1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let part: String = title.chars().skip(1).take(4).collect::<String>().to_uppercase();
    let want: Vec<String> = sqlx::query_scalar(
        "SELECT c.id FROM college c JOIN organization o ON o.id = c.org_id WHERE o.title LIKE ? ORDER BY c.id",
    )
    .bind(format!("%{part}%"))
    .fetch_all(pool)
    .await
    .unwrap();
    assert!(!want.is_empty(), "the search term matches a college");
    let found = t.get(&list(&format!("search={}", crate::common::form_encode(&part))), None).await;
    assert_eq!(ids(&found.ok()["data"]), want);
    let none = t.get(&list("search=%25%25zzqq"), None).await;
    assert_eq!(none.ok()["pagination"]["count"], 0);

    // The second page of five.
    let page = t.get("dashboard/college/?perPage=5&pageIndex=2", None).await;
    let body = page.ok();
    assert_eq!(ids(&body["data"]), by_id[5..10].to_vec());
    assert_eq!(body["pagination"]["isPrev"], true);
    assert_eq!(body["pagination"]["count"], by_id.len());
}

#[tokio::test]
async fn one_college_and_methods() {
    let Some(t) = TestApp::start().await else { return };
    let id: String =
        sqlx::query_scalar("SELECT id FROM college ORDER BY id DESC LIMIT 1").fetch_one(&t.pool).await.unwrap();
    let all = t.get("dashboard/college/?perPage=1000", None).await;
    let full = all.ok()["data"].as_array().unwrap().iter().find(|c| c["id"] == id.as_str()).unwrap().clone();
    let one = t.get(&format!("dashboard/college/{id}/"), None).await;
    let body = one.ok();
    assert_eq!(body["data"], json!([full]));
    assert_eq!(body["pagination"]["count"], 1);
    let missing = t.get("dashboard/college/no-such-college/", None).await;
    assert_eq!(
        missing.ok(),
        &json!({"data": [], "pagination": {"count": 0, "totalPages": 1, "isNext": false, "isPrev": false, "nextPage": null}})
    );

    let patch = t.json("PATCH", "dashboard/college/", None, &json!({})).await;
    assert_eq!((patch.status.as_u16(), patch.general()), (405, Some("Method \"PATCH\" not allowed.")));
    let get = t.get("dashboard/college/change-college/", None).await;
    assert_eq!((get.status.as_u16(), get.general()), (405, Some("Method \"GET\" not allowed.")));
}
