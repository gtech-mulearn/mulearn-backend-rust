//! Admin user management, reads: the list, the file and one user.

use std::io::Read;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{U, bare, lock, strip};
use crate::common::{ACTIVE, TestApp, admin, pick, someone, token};

/// An active user with a wallet, a level and an interest group.
const LISTED: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)
    AND EXISTS (SELECT 1 FROM user_lvl_link l WHERE l.user_id = u.id)
    AND EXISTS (SELECT 1 FROM user_ig_link g WHERE g.user_id = u.id)";

/// `text` for a query string (spaces and the reserved marks escaped).
fn q(text: &str) -> String {
    text.replace('%', "%25").replace(' ', "%20").replace('&', "%26").replace('+', "%2B").replace('#', "%23")
}

fn ids(page: &Value) -> Vec<&str> {
    page["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn the_list_filters_active_users_like_django() {
    let _all = crate::common::every_account().await;
    let Some(t) = TestApp::start().await else { return };
    let u = pick(&t.pool, LISTED, 0).await;
    let (karma, level, ig): (i64, String, String) = sqlx::query_as(
        "SELECT w.karma, lv.name, (SELECT g.ig_id FROM user_ig_link g WHERE g.user_id = w.user_id ORDER BY g.id LIMIT 1)
           FROM wallet w JOIN user_lvl_link l ON l.user_id = w.user_id JOIN level lv ON lv.id = l.level_id
          WHERE w.user_id = ?",
    )
    .bind(&u.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let tok = token(&admin(&t.pool).await);
    let find = |query: String| {
        let (t, tok, muid) = (&t, &tok, u.muid.clone());
        async move { t.get(&format!("{U}/?search={}&{query}", q(&muid)), Some(tok)).await }
    };
    let page = find(String::new()).await;
    let row = page.ok()["data"].as_array().unwrap().iter().find(|r| r["id"] == json!(u.id)).unwrap().clone();
    let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, users::admin::HEADER);
    assert_eq!((&row["karma"], &row["level"], &row["muid"]), (&json!(karma), &json!(level), &json!(u.muid)));
    assert!(row["created_at"].as_str().unwrap().ends_with('Z'));
    let has = |res: &crate::common::Res| ids(res.ok()).contains(&u.id.as_str());
    assert!(has(&find(format!("minKarma={karma}")).await) && has(&find("minKarma=".into()).await));
    assert!(!has(&find(format!("minKarma={}", karma + 1)).await));
    find("minKarma=many".into()).await.assert_bad(users::admin::BAD_KARMA);
    assert!(has(&find(format!("level={}", q(&level.to_uppercase()))).await), "the level matches as MySQL compares");
    assert!(!has(&find("level=no-such-level".into()).await));
    assert!(has(&find(format!("interestGroupIds=none,%20{ig}")).await));
    assert!(has(&find(format!("interestGroupIds=none&interestGroupIds={ig}")).await));
    for key in ["interestGroupIds", "skillIds", "achievementIds"] {
        assert!(!has(&find(format!("{key}=none")).await), "{key}");
    }

    let suspended = pick(&t.pool, "u.suspended_at IS NOT NULL", 0).await;
    let res = t.get(&format!("{U}/?search={}", q(&suspended.muid)), Some(&tok)).await;
    assert!(!ids(res.ok()).contains(&suspended.id.as_str()));
    let res = t.get(&format!("{U}/?sortBy=-karma&perPage=20"), Some(&tok)).await;
    let page = res.ok();
    let active: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM `user` u WHERE {ACTIVE}")))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(page["pagination"]["count"], json!(active));
    let karmas: Vec<i64> = page["data"].as_array().unwrap().iter().map(|r| r["karma"].as_i64().unwrap_or(-1)).collect();
    assert!(karmas.windows(2).all(|w| w[0] >= w[1]), "{karmas:?}");
    let res = t.get(&format!("{U}/"), Some(&token(&someone(&t.pool).await))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_file_holds_every_active_user_and_is_recorded() {
    let _all = crate::common::every_account().await;
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    // A run that failed before its cleanup left its record.
    forget_exports(&t.pool, &admin.id).await;
    let res = t.get(&format!("{U}/csv/"), Some(&token(&admin))).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-disposition"], "attachment; filename=\"User.csv\"");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    let lines: Vec<&str> = text.split_terminator("\r\n").collect();
    assert_eq!(lines[0], users::admin::HEADER.join(","));
    let active: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM `user` u WHERE {ACTIVE}")))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(i64::try_from(lines.len() - 1).unwrap(), active, "pages of 500 add up to every active user");
    let first: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT u.id FROM `user` u WHERE {ACTIVE} ORDER BY u.id LIMIT 1"
    )))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(lines[1].starts_with(&first), "by id");
    let logged: Vec<String> = sqlx::query_scalar(
        "SELECT CAST(new_data AS CHAR) FROM system_action_log WHERE action_type = 'USER_EXPORT' AND entity_id = 'csv/'
          AND actor_user_id = ?",
    )
    .bind(&admin.id)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(logged, [format!(r#"{{"rows": {active}}}"#)]);
    forget_exports(&t.pool, &admin.id).await;
}

#[tokio::test]
async fn one_user_shows_every_link_by_link_id() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let user = bare(&t.pool, 19).await;
    let tok = token(&admin(&t.pool).await);
    let shown = t.get(&format!("{U}/{}/", user.id), Some(&tok)).await;
    assert_eq!((&shown.ok()["organizations"], &shown.ok()["role"]), (&Value::Null, &json!([])));
    let (low, high) = two_new_groups(&t.pool, &user.id).await;
    let (college, community, dept): (String, String, String) = sqlx::query_as(
        "SELECT (SELECT o.id FROM organization o JOIN district d ON d.id = o.district_id WHERE o.org_type = 'College'
                  ORDER BY o.id LIMIT 1),
                (SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id LIMIT 1),
                (SELECT id FROM department ORDER BY id LIMIT 1)",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    for (link, org, dept) in [("0", &community, None), ("1", &college, Some(&dept))] {
        sqlx::query(
            "INSERT INTO user_organization_link (id, user_id, org_id, department_id, graduation_year, verified, created_by,
                                                 created_at) VALUES (CONCAT(?, SUBSTRING(UUID(), 2)), ?, ?, ?, '2027', 1, ?, UTC_TIMESTAMP())",
        )
        .bind(link)
        .bind(&user.id)
        .bind(org)
        .bind(dept)
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at)
         SELECT CONCAT('0', SUBSTRING(UUID(), 2)), ?, r.id, 0, ?, UTC_TIMESTAMP() FROM role r WHERE r.title = 'Enabler'",
    )
    .bind(&user.id)
    .bind(&user.id)
    .execute(&t.pool)
    .await
    .unwrap();
    let place: (String, String, String) = sqlx::query_as(
        "SELECT d.id, s.id, s.country_id FROM organization o JOIN district d ON d.id = o.district_id
           JOIN zone z ON z.id = d.zone_id JOIN state s ON s.id = z.state_id WHERE o.id = ?",
    )
    .bind(&college)
    .fetch_one(&t.pool)
    .await
    .unwrap();

    let res = t.get(&format!("{U}/{}/", user.id), Some(&tok)).await;
    let got = res.ok();
    let keys: Vec<&str> = got.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "user_id",
            "full_name",
            "email",
            "mobile",
            "gender",
            "discord_id",
            "dob",
            "role",
            "organizations",
            "interest_groups",
            "district"
        ]
    );
    let enabler: String =
        sqlx::query_scalar("SELECT id FROM role WHERE title = 'Enabler'").fetch_one(&t.pool).await.unwrap();
    assert_eq!(got["role"], json!([enabler]), "pending links too");
    assert_eq!(got["organizations"][0], json!({"org": community, "org_type": "Community"}), "link id order");
    assert_eq!(
        got["organizations"][1],
        json!({"org": college, "org_type": "College", "department": dept, "graduation_year": "2027",
               "country": place.2, "state": place.1, "district": place.0})
    );
    let by_link: Vec<String> = sqlx::query_scalar("SELECT ig_id FROM user_ig_link WHERE user_id = ? ORDER BY id")
        .bind(&user.id)
        .fetch_all(&t.pool)
        .await
        .unwrap();
    assert_eq!(got["interest_groups"], json!(by_link), "link id order");
    let at = |ig: &str| by_link.iter().position(|x| x == ig).unwrap();
    assert!(at(&high) < at(&low), "not group id order");
    t.get(&format!("{U}/no-such-user/"), Some(&tok)).await.assert_bad(users::admin::NOT_AVAILABLE);
    strip(&t.pool, &user).await;
    sqlx::query("DELETE FROM user_ig_link WHERE user_id = ? AND ig_id IN (?, ?)")
        .bind(&user.id)
        .bind(&low)
        .bind(&high)
        .execute(&t.pool)
        .await
        .unwrap();
}

/// Links `user` to two groups they lack, the higher group id under the lower
/// link id; returns the groups (lower id first).
/// Removes `admin`'s export records.
async fn forget_exports(pool: &sqlx::MySqlPool, admin: &str) {
    sqlx::query(
        "DELETE FROM system_action_log WHERE action_type = 'USER_EXPORT' AND entity_id = 'csv/' AND actor_user_id = ?",
    )
    .bind(admin)
    .execute(pool)
    .await
    .unwrap();
}

async fn two_new_groups(pool: &sqlx::MySqlPool, user: &str) -> (String, String) {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM interest_group WHERE id NOT IN (SELECT ig_id FROM user_ig_link WHERE user_id = ?) ORDER BY id LIMIT 2",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap();
    for (link, ig) in [("0", &ids[1]), ("f", &ids[0])] {
        sqlx::query(
            "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at)
             VALUES (CONCAT(?, SUBSTRING(UUID(), 2)), ?, ?, ?, UTC_TIMESTAMP())",
        )
        .bind(link)
        .bind(user)
        .bind(ig)
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    }
    (ids[0].clone(), ids[1].clone())
}
