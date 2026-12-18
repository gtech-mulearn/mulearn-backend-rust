//! ig-edit: the whole list replaced in one transaction, member-label roles
//! only (B23), and saving while Django's cache is down.

use serde_json::{Value, json};

use super::{P, mentions};
use crate::common::{PUBLIC, TestApp, pick, token};

#[tokio::test]
async fn interest_groups_are_replaced_in_one_transaction() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 504).await;
    let tok = token(&user);
    let path = format!("{P}/ig-edit/");
    let igs: Vec<(String, String)> = sqlx::query_as("SELECT id, name FROM interest_group ORDER BY name, id LIMIT 2")
        .fetch_all(&t.pool)
        .await
        .unwrap();
    let ids: Vec<&str> = igs.iter().map(|(id, _)| id.as_str()).collect();

    let saved = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": ids})).await;
    assert_eq!(saved.general(), Some("Interest Group edited successfully"));
    let listed = t.get(&path, Some(&tok)).await;
    let expected: Vec<Value> = igs.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    assert_eq!(listed.ok(), &json!(expected));
    t.upstream.wait_for_hook(&format!("user<|=|>update<|=|>{}", user.id)).await;
    let levels: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_ig_lvl_link WHERE user_id = ? AND ig_id IN (?, ?)")
        .bind(&user.id)
        .bind(ids[0])
        .bind(ids[1])
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(levels, 2, "new groups start at level 1");

    let dup = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": [ids[0], ids[0]]})).await;
    assert!(mentions(&dup, "Duplicate interest groups are not allowed"), "{}", dup.json);
    let unknown =
        t.json("PATCH", &path, Some(&tok), &json!({"interest_group": [uuid::Uuid::new_v4().to_string()]})).await;
    assert!(mentions(&unknown, "One or more interest groups are invalid"));
    let not_uuid = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": ["x", ids[0]]})).await;
    assert!(not_uuid.response()["interest_group"]["0"].is_array(), "{}", not_uuid.json);
    let many: Vec<String> = (0..20).map(|_| uuid::Uuid::new_v4().to_string()).collect();
    let too_many = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": many})).await;
    assert!(mentions(&too_many, "Cannot select more than"), "{}", too_many.json);
    let required = t.json("PATCH", &path, Some(&tok), &json!({})).await;
    assert!(mentions(&required, "This field is required."));

    let cleared = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": []})).await;
    cleared.ok();
    assert_eq!(t.get(&path, Some(&tok)).await.ok(), &json!([]));
}

/// B23: ig-edit grants and removes interest-group member labels only, and
/// leaves every other role link as it was.
#[tokio::test]
async fn interest_groups_only_touch_member_label_roles() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 520).await;
    let tok = token(&user);
    let path = format!("{P}/ig-edit/");
    let fixed = "Lead Enabler";
    // Sorts after the first seeded groups by id and by name, so other tests never pick it.
    let lookalike = "ffffffff-ffff-4fff-8fff-0000000000b2";
    drop_role(&t, &user.id, fixed).await; // left over by an interrupted run
    sqlx::query(
        "INSERT INTO interest_group (id, name, code, category, updated_by, updated_at, created_by, created_at, status)
         SELECT ?, ?, 'B23', 'coder', u.id, UTC_TIMESTAMP(), u.id, UTC_TIMESTAMP(), 'active' FROM user u WHERE u.id = ?
         ON DUPLICATE KEY UPDATE name = ?",
    )
    .bind(lookalike)
    .bind(fixed)
    .bind(&user.id)
    .bind(fixed)
    .execute(&t.pool)
    .await
    .unwrap();
    let (real, label): (String, String) =
        sqlx::query_as("SELECT id, name FROM interest_group WHERE id <> ? ORDER BY name, id LIMIT 1")
            .bind(lookalike)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let held = |title: String| {
        let pool = t.pool.clone();
        let id = user.id.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?",
            )
            .bind(id)
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    let redis = redis::Client::open("redis://127.0.0.1:6390/1")
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .expect("Django's Redis on 6390");
    let version_key = format!(":1:verified_roles:version:{}", user.id.to_lowercase().replace('-', ""));
    let version = |mut conn: redis::aio::MultiplexedConnection| {
        let key = version_key.clone();
        async move { redis::cmd("GET").arg(key).query_async::<Option<i64>>(&mut conn).await.unwrap() }
    };
    let before = version(redis.clone()).await;

    t.json("PATCH", &path, Some(&tok), &json!({"interest_group": [&real, lookalike]})).await.ok();
    assert_eq!(held(label.clone()).await, 1, "the member label is granted (reseed mu_test if this fails)");
    let after = version(redis.clone()).await;
    assert!(after.is_some() && after != before, "Django's role cache is told: {before:?} -> {after:?}");
    assert_eq!(held(fixed.to_owned()).await, 0, "a group named like a fixed role grants nothing");

    // The user now really holds the fixed role; clearing the groups keeps it.
    let granted = sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
         SELECT UUID(), ?, r.id, 1, ?, UTC_TIMESTAMP(), 1, 0 FROM role r WHERE r.title = ?",
    )
    .bind(&user.id)
    .bind(&user.id)
    .bind(fixed)
    .execute(&t.pool)
    .await
    .unwrap();
    assert_eq!(granted.rows_affected(), 1, "mu_test has a {fixed} role");
    t.json("PATCH", &path, Some(&tok), &json!({"interest_group": []})).await.ok();
    assert_eq!(held(label).await, 0, "the member label goes with the group");
    assert_eq!(held(fixed.to_owned()).await, 1, "a role that is not a member label stays");

    drop_role(&t, &user.id, fixed).await;
}

async fn drop_role(t: &TestApp, user: &str, title: &str) {
    sqlx::query("DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?")
        .bind(user)
        .bind(title)
        .execute(&t.pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn interest_groups_save_when_the_django_cache_is_down() {
    let Some(pending) =
        crate::common::Pending::new(&[("MULEARN_RS_DJANGO_CACHE_REDIS", "redis://127.0.0.1:1/1")]).await
    else {
        return;
    };
    let t = pending.start().await;
    let user = pick(&t.pool, PUBLIC, 508).await;
    let ig: String =
        sqlx::query_scalar("SELECT id FROM interest_group ORDER BY id LIMIT 1").fetch_one(&t.pool).await.unwrap();
    let res = t.json("PATCH", &format!("{P}/ig-edit/"), Some(&token(&user)), &json!({"interest_group": [ig]})).await;
    assert_eq!(res.general(), Some("Interest Group edited successfully"));
}
