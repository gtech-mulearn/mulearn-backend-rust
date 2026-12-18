//! `public/campus-details/{code}/`: every section against SQL written apart
//! from the route's, an execom member added for the test, and the limit.

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{TestApp, request};

const CODE: &str = "CE0010";
const MEMBER: &str =
    "EXISTS (SELECT 1 FROM user_organization_link m WHERE m.user_id = {u} AND m.org_id = ? AND m.verified = 1)";

fn member(col: &str) -> String {
    MEMBER.replace("{u}", col)
}

async fn scalar(pool: &MySqlPool, sql: &str, org: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).bind(org).fetch_one(pool).await.unwrap()
}

fn col<'a>(rows: &'a Value, key: &str) -> Vec<&'a Value> {
    rows.as_array().unwrap().iter().map(|r| &r[key]).collect()
}

async fn check_totals(pool: &MySqlPool, d: &Value, org: &str) {
    let users = format!("SELECT COUNT(*) FROM `user` u WHERE {}", member("u.id"));
    assert_eq!(d["total_members"], json!(scalar(pool, &users, org).await));
    let karma = format!("SELECT CAST(COALESCE(SUM(w.karma), 0) AS SIGNED) FROM wallet w WHERE {}", member("w.user_id"));
    assert_eq!(d["total_karma"], json!(scalar(pool, &karma, org).await));
    let active = format!(
        "SELECT COUNT(*) FROM wallet w WHERE {} AND w.karma_last_updated_at >= UTC_TIMESTAMP() - INTERVAL 30 DAY",
        member("w.user_id")
    );
    assert_eq!(d["active_members"], json!(scalar(pool, &active, org).await));
    let ahead = "SELECT COUNT(*) FROM organization a JOIN organization o ON o.id = ?
        WHERE a.org_type = 'College' AND a.cached_member_count > 0 AND (a.cached_total_karma, -UNIX_TIMESTAMP(a.created_at))
        > (o.cached_total_karma, -UNIX_TIMESTAMP(o.created_at))";
    assert_eq!(d["rank"], json!(scalar(pool, ahead, org).await + 1));
    let socials: Vec<String> =
        sqlx::query_scalar("SELECT url FROM campus_social_link WHERE org_id = ? ORDER BY created_at, id")
            .bind(org)
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(
        col(&d["social_links"], "url"),
        socials.iter().map(|s| json!(s)).collect::<Vec<_>>().iter().collect::<Vec<_>>()
    );
}

async fn check_learners(pool: &MySqlPool, res: &Value, org: &str) {
    let sql = format!(
        "SELECT u.muid FROM wallet w JOIN `user` u ON u.id = w.user_id WHERE {}
         ORDER BY w.karma DESC, w.created_at, w.user_id LIMIT 20",
        member("w.user_id")
    );
    let muids: Vec<Value> = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql))
        .bind(org)
        .fetch_all(pool)
        .await
        .unwrap()
        .into_iter()
        .map(Value::from)
        .collect();
    assert_eq!(col(&res["top_learners"], "muid"), muids.iter().collect::<Vec<_>>());
    let top10 = &res["campus_details"]["top_10_campus_leaderboard"];
    assert_eq!(col(top10, "muid"), muids.iter().take(10).collect::<Vec<_>>());
    assert_eq!(col(top10, "rank"), (1..=10).map(Value::from).collect::<Vec<_>>().iter().collect::<Vec<_>>());
}

async fn check_groups(pool: &MySqlPool, res: &Value, org: &str) {
    // Each group's current members, counted once, and their karma.
    let sql = format!(
        "SELECT ig.code, COUNT(DISTINCT l.user_id),
                (SELECT CAST(SUM(w.karma) AS SIGNED) FROM wallet w WHERE w.user_id IN
                   (SELECT l2.user_id FROM user_ig_link l2 WHERE l2.ig_id = ig.id AND l2.is_active = 1 AND {}))
         FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id WHERE l.is_active = 1 AND {}
         GROUP BY ig.id, ig.code, ig.name ORDER BY COUNT(DISTINCT l.user_id) DESC, ig.name, ig.id",
        member("l2.user_id"),
        member("l.user_id")
    );
    let rows: Vec<(String, i64, Option<i64>)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(org).bind(org).fetch_all(pool).await.unwrap();
    let shown: Vec<(String, i64, Option<i64>)> = res["ig_details"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["ig_code"].as_str().unwrap().to_owned(), r["members"].as_i64().unwrap(), r["total_karma"].as_i64()))
        .collect();
    assert_eq!(shown, rows);
    let circles: Vec<(String, i64)> = sqlx::query_as(
        "SELECT lc.title, COUNT(u.id) FROM learning_circle lc LEFT JOIN user_circle_link u ON u.circle_id = lc.id AND u.accepted
         WHERE lc.org_id = ? GROUP BY lc.id, lc.title ORDER BY COUNT(u.id) DESC, lc.title, lc.id",
    )
    .bind(org)
    .fetch_all(pool)
    .await
    .unwrap();
    let shown: Vec<(String, i64)> = res["lc_details"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["title"].as_str().unwrap().to_owned(), r["members"].as_i64().unwrap()))
        .collect();
    assert_eq!(shown, circles);
    let chapters = &res["campus_details"]["active_ig_chapters"];
    let sql = format!(
        "SELECT ig.code, (SELECT COUNT(DISTINCT l.user_id) FROM user_ig_link l WHERE l.ig_id = c.ig_id AND l.is_active = 1
                          AND l.assignment_type = 'LEARNER' AND {})
         FROM campus_ig_chapter c JOIN interest_group ig ON ig.id = c.ig_id WHERE c.org_id = ? AND c.is_active = 1
         ORDER BY c.created_at, c.id",
        member("l.user_id")
    );
    let rows: Vec<(String, i64)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(org).bind(org).fetch_all(pool).await.unwrap();
    let shown: Vec<(String, i64)> = chapters
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["ig_code"].as_str().unwrap().to_owned(), r["member_count"].as_i64().unwrap()))
        .collect();
    assert_eq!(shown, rows);
    // Each active member under the category of their first learner group.
    let sql = format!(
        "SELECT COALESCE((SELECT ig.category FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
                          WHERE l.user_id = u.id AND l.is_active = 1 AND l.assignment_type = 'LEARNER'
                          ORDER BY l.created_at, l.id LIMIT 1), 'unclustered') c,
                COALESCE((SELECT w.karma FROM wallet w WHERE w.user_id = u.id), 0)
         FROM `user` u WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL AND {}",
        member("u.id")
    );
    let users: Vec<(String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(org).fetch_all(pool).await.unwrap();
    let mut expected = serde_json::Map::new();
    let mut cats: Vec<&String> = users.iter().map(|u| &u.0).collect();
    cats.sort();
    cats.dedup();
    for c in cats {
        let of: Vec<i64> = users.iter().filter(|u| &u.0 == c).map(|u| u.1).collect();
        expected.insert(c.clone(), json!({"total_karma": of.iter().sum::<i64>(), "member_count": of.len()}));
    }
    assert_eq!(res["campus_details"]["karma_by_cluster"], Value::Object(expected));
}

/// One test: it adds an execom role the other steps would otherwise see.
#[tokio::test]
async fn campus_page() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    t.get("public/campus-details/w1t-none/", None).await.assert_bad("College not found");
    let org: String = sqlx::query_scalar("SELECT id FROM organization WHERE code = ? AND org_type = 'College'")
        .bind(CODE)
        .fetch_one(pool)
        .await
        .unwrap();
    let sql = format!("SELECT u.id FROM `user` u WHERE {} ORDER BY u.id LIMIT 1", member("u.id"));
    let user: String = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&org).fetch_one(pool).await.unwrap();
    let (role, link) = ("w1t-campus-execom-role", "w1t-campus-execom-link");
    sqlx::query(
        "INSERT INTO role (id, title, description, is_execom_role, updated_by, updated_at, created_by, created_at)
         VALUES (?, 'w1tWEB CampusIGLead', 'test', 1, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(role)
    .bind(&user)
    .bind(&user)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at) VALUES (?, ?, ?, 1, ?, UTC_TIMESTAMP())",
    )
    .bind(link)
    .bind(&user)
    .bind(role)
    .bind(&user)
    .execute(pool)
    .await
    .unwrap();
    let revoked = "w1t-campus-execom-revoked";
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, created_by, created_at)
         VALUES (?, ?, ?, 1, 0, ?, UTC_TIMESTAMP())",
    )
    .bind(revoked)
    .bind(&user)
    .bind(role)
    .bind(&user)
    .execute(pool)
    .await
    .unwrap();
    let lead_link = "w1t-campus-lead-link";
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at)
         SELECT ?, ?, r.id, 1, ?, UTC_TIMESTAMP() FROM role r WHERE r.title = 'Campus Lead' ORDER BY r.id LIMIT 1",
    )
    .bind(lead_link)
    .bind(&user)
    .bind(&user)
    .execute(pool)
    .await
    .unwrap();
    let res = t.get(&format!("public/campus-details/{CODE}/"), None).await;
    sqlx::query("DELETE FROM user_role_link WHERE id IN (?, ?, ?)")
        .bind(link)
        .bind(revoked)
        .bind(lead_link)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM role WHERE id = ?").bind(role).execute(pool).await.unwrap();

    let body = res.ok();
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["campus_details", "top_learners", "ig_details", "lc_details"]);
    let d = &body["campus_details"];
    let keys: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "org_id",
            "college_name",
            "campus_code",
            "campus_zone",
            "total_karma",
            "total_members",
            "active_members",
            "rank",
            "social_links",
            "campus_lead",
            "execom",
            "top_10_campus_leaderboard",
            "active_ig_chapters",
            "karma_by_cluster",
        ]
    );
    assert_eq!((&d["org_id"], &d["campus_code"]), (&json!(org), &json!(CODE)));
    let execom = d["execom"].as_array().unwrap();
    let added = execom.iter().find(|e| e["id"] == link).expect("the added execom member");
    assert!(!execom.iter().any(|e| e["id"] == revoked), "a revoked link is not shown");
    let lead = &d["campus_lead"];
    let lead_keys: Vec<&str> = lead.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(lead_keys, ["user_id", "full_name", "muid", "profile_pic", "role"]);
    assert_eq!((&lead["user_id"], &lead["role"]), (&json!(user), &json!("Campus Lead")));
    assert_eq!((&added["user_id"], &added["ig_name"]), (&json!(user), &json!("w1tWEB")));
    check_totals(pool, d, &org).await;
    check_learners(pool, body, &org).await;
    check_groups(pool, body, &org).await;
}

#[tokio::test]
async fn campus_page_limit() {
    let Some(t) = TestApp::start().await else { return };
    let from = |ip: &str| {
        request("GET", "public/campus-details/w1t-none/", None)
            .header("x-forwarded-for", ip)
            .body(Body::empty())
            .unwrap()
    };
    for _ in 0..60 {
        assert_eq!(t.call(from("198.51.100.4")).await.status, StatusCode::BAD_REQUEST);
    }
    let res = t.call(from("198.51.100.4")).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(res.general().unwrap().starts_with("Request was throttled. Expected available in "), "{}", res.json);
    assert_eq!(t.call(from("198.51.100.5")).await.status, StatusCode::BAD_REQUEST);
}
