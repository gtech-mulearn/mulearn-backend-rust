//! Public boards against SQL written apart from the routes': the top 100 by
//! karma, the top 100 of some interest groups and the TOP100 programme
//! board (seeded by `tools/seed_w1.py`).

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{TestApp, form_encode, put_picture};

async fn strings(pool: &MySqlPool, sql: &str, bind: &str) -> Vec<String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).bind(bind).fetch_all(pool).await.unwrap()
}

/// Active interest groups of a user, in the order joined.
async fn igs_of(pool: &MySqlPool, user: &str) -> Vec<String> {
    let sql = "SELECT ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
               WHERE l.user_id = ? AND l.is_active = 1 ORDER BY l.id";
    strings(pool, sql, user).await
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

/// The top 100 users by wallet karma, as `(id, full_name, karma)`.
async fn top_100(pool: &MySqlPool) -> Vec<(String, String, Option<i64>)> {
    sqlx::query_as(
        "SELECT u.id, u.full_name, w.karma FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id
         WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL
           AND u.id NOT IN (SELECT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id
                            WHERE r.title = 'Mentor' OR r.title = 'Enabler')
         ORDER BY COALESCE(w.karma, -1) DESC, u.id LIMIT 100",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn top_100_by_karma() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    // Profile tests briefly change a wallet, which can swap two neighbours.
    let (board, _) = crate::common::settled(
        || async { top_100(pool).await.into_iter().map(|(_, name, karma)| (json!(name), json!(karma))).collect() },
        || async {
            let res = t.get("public/leaderboard/top-100/", None).await;
            let board = res.ok().as_array().unwrap().clone();
            let shown: Vec<(Value, Value)> =
                board.iter().map(|b| (b["full_name"].clone(), b["karma"].clone())).collect();
            (board, shown)
        },
    )
    .await;
    for shown in &board {
        assert_eq!(keys(shown), ["full_name", "karma", "interest_groups", "organizations"]);
    }
    let rows = top_100(pool).await;
    let (first, ..) = &rows[0];
    assert_eq!(board[0]["interest_groups"], json!(igs_of(pool, first).await));
    let orgs = "SELECT o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                WHERE l.user_id = ? ORDER BY l.id";
    assert_eq!(board[0]["organizations"], json!(strings(pool, orgs, first).await));
}

#[tokio::test]
async fn top_100_of_interest_groups() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    assert_eq!(t.get("public/list-ig-top100/", None).await.ok(), &json!([]));
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT ig.name FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
         JOIN interest_group ig ON ig.id = t.ig_id WHERE k.appraiser_approved = 1
         GROUP BY ig.id, ig.name ORDER BY COUNT(DISTINCT k.user_id) DESC, ig.id LIMIT 2",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(names.len(), 2, "seed has approved logs in two groups");
    let expected: Vec<(String, i64)> = sqlx::query_as(
        "SELECT k.user_id, CAST(SUM(k.karma) AS SIGNED) s FROM karma_activity_log k
         JOIN task_list t ON t.id = k.task_id JOIN interest_group ig ON ig.id = t.ig_id
         WHERE k.appraiser_approved = 1 AND (ig.name = ? OR ig.name = ?)
         GROUP BY k.user_id ORDER BY s DESC, k.user_id LIMIT 100",
    )
    .bind(&names[0])
    .bind(&names[1])
    .fetch_all(pool)
    .await
    .unwrap();
    let q = form_encode;
    let path =
        format!("public/list-ig-top100/?ig_name={}&ig_name={}&ig_name={}", q(&names[1]), q(&names[0]), q(&names[1]));
    let res = t.get(&path, None).await;
    let board = res.ok().as_array().unwrap();
    let shown: Vec<(String, i64)> =
        board.iter().map(|r| (r["userid"].as_str().unwrap().to_owned(), r["ig_karma"].as_i64().unwrap())).collect();
    assert_eq!(shown, expected);
    let first = &board[0];
    assert_eq!(keys(first), ["userid", "muid", "full_name", "ig_karma", "igs"]);
    assert_eq!(first["igs"], json!(igs_of(pool, first["userid"].as_str().unwrap()).await));
    let swapped = format!("public/list-ig-top100/?ig_name={}&ig_name={}", q(&names[0]), q(&names[1]));
    assert_eq!(t.get(&swapped, None).await.bytes, res.bytes, "same names, same cached answer");
}

#[tokio::test]
async fn top100_programme_board() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let expected: Vec<(String, i64)> = sqlx::query_as(
        "SELECT k.user_id, CAST(SUM(k.karma) AS SIGNED) s FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
         WHERE t.event = 'TOP100' AND k.appraiser_approved = 1 AND EXISTS (
             SELECT 1 FROM karma_activity_log p JOIN task_list pt ON pt.id = p.task_id
             WHERE p.user_id = k.user_id AND pt.hashtag = '#thc-realworld-problem-proposal' AND p.appraiser_approved = 1)
         GROUP BY k.user_id ORDER BY s DESC, MAX(k.created_at), k.user_id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert!(expected.len() >= 15, "seed has the TOP100 participants");
    let first = &expected[0].0;
    put_picture(&t.media, "profile", first);
    let res = t.get("top100/leaderboard/", None).await;
    let board = res.ok().as_array().unwrap();
    let shown: Vec<(String, i64)> = board
        .iter()
        .map(|r| (r["id"].as_str().unwrap().to_owned(), r["total_karma"].as_f64().unwrap() as i64))
        .collect();
    assert_eq!(shown, expected);
    let top = &board[0];
    assert_eq!(keys(top), ["id", "full_name", "profile_pic", "total_karma", "org", "dis", "state", "time_"]);
    assert_eq!(top["profile_pic"], json!(format!("http://media.test/muback-media/user/profile/{first}.png")));
    assert!(board[1]["profile_pic"].is_null());
    let raw = std::str::from_utf8(&res.bytes).unwrap();
    assert!(raw.contains(&format!("\"total_karma\":{}.0", expected[0].1)), "a float, as DRF writes a decimal");
    let time = top["time_"].as_str().unwrap();
    assert!(
        chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M:%S%.f").is_ok() && !time.ends_with('Z'),
        "{time}"
    );
    let (org, dis): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT o.title, d.name FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         LEFT JOIN district d ON d.id = o.district_id
         WHERE l.user_id = ? AND o.org_type IN ('College', 'School', 'Company') ORDER BY l.id LIMIT 1",
    )
    .bind(first)
    .fetch_optional(pool)
    .await
    .unwrap()
    .unwrap_or_default();
    if let Some(org) = org {
        assert_eq!(top["org"], json!(org));
        if dis.is_some() {
            assert_eq!(top["dis"], json!(dis));
        }
    }
}
