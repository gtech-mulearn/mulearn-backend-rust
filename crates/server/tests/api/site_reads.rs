//! Public site reads: app version, landing counts, IG names, levels,
//! profile pictures and GTA Sandshore (through the fake upstream).

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Pending, TestApp, pick, put_picture};

async fn count(pool: &MySqlPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).fetch_one(pool).await.unwrap()
}

/// The six values as Django builds them: exact keys, `""` when missing.
async fn app_versions(pool: &MySqlPool) -> Value {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT `key`, value FROM system_setting WHERE `key` LIKE 'app\\_%'")
            .fetch_all(pool)
            .await
            .unwrap();
    let mut out = serde_json::Map::new();
    for platform in ["android", "ios"] {
        let mut fields = serde_json::Map::new();
        for field in ["min_version", "latest_version", "store_url"] {
            let key = format!("app_{platform}_{field}");
            let value = rows.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v.as_str());
            fields.insert(field.into(), json!(value));
        }
        out.insert(platform.into(), Value::Object(fields));
    }
    Value::Object(out)
}

#[tokio::test]
async fn app_version_reads_exact_keys() {
    let _settings = crate::catalog::settings_lock().await;
    let Some(t) = TestApp::start().await else { return };
    let res = t.get("app/version/", None).await;
    assert_eq!(res.ok(), &app_versions(&t.pool).await);
    // Django's key order: platform, then min, latest, store.
    let body = std::str::from_utf8(&res.bytes).unwrap();
    assert!(body.contains(r#"{"android":{"min_version":"#) && body.contains(r#"","store_url":"#), "{body}");

    // The rest changes the `app_ios_store_url` row, so only where there is none (the seeds have none).
    let taken: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM system_setting WHERE `key` = 'app_ios_store_url'")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    if taken > 0 {
        return;
    }
    let put = |key: &'static str| {
        sqlx::query(
            "INSERT INTO system_setting (`key`, value, updated_at, created_at)
             VALUES (?, 'https://apps.test/mulearn', UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(key)
    };
    let clear = "DELETE FROM system_setting WHERE `key` = 'app_ios_store_url'";
    // A key in another case is not the key (the collation would match it).
    put("APP_IOS_STORE_URL").execute(&t.pool).await.unwrap();
    let res = t.get("app/version/", None).await;
    sqlx::query(clear).execute(&t.pool).await.unwrap();
    assert_eq!(res.ok()["ios"]["store_url"], "");
    // A new value shows at once (no cache).
    put("app_ios_store_url").execute(&t.pool).await.unwrap();
    let res = t.get("app/version/", None).await;
    sqlx::query(clear).execute(&t.pool).await.unwrap();
    assert_eq!(res.ok()["ios"]["store_url"], "https://apps.test/mulearn");
}

#[tokio::test]
async fn global_count_matches_the_tables() {
    let _all = crate::common::every_account().await;
    // Group tests add and activate groups; hold their lock while comparing.
    let _groups = crate::groups::serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let orgs: Vec<(String, i64)> = sqlx::query_as(
        "SELECT org_type, COUNT(*) FROM organization WHERE org_type IN ('College', 'Company', 'Community')
         GROUP BY org_type ORDER BY org_type",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let roles: Vec<(String, i64)> = sqlx::query_as(
        "SELECT r.title, COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id
         WHERE r.title IN ('Mentor', 'Enabler') GROUP BY r.title ORDER BY r.title",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let want = json!({
        "members": count(pool, "SELECT COUNT(*) FROM `user` WHERE suspended_at IS NULL AND suspended_by IS NULL").await,
        "org_type_counts": orgs.iter().map(|(o, n)| json!({"org_type": o, "org_count": n})).collect::<Vec<_>>(),
        "enablers_mentors_count": roles.iter().map(|(r, n)| json!({"role__title": r, "role_count": n})).collect::<Vec<_>>(),
        "ig_count": count(pool, "SELECT COUNT(*) FROM interest_group WHERE status = 'active'").await,
        "learning_circle_count": count(pool, "SELECT COUNT(*) FROM learning_circle").await,
    });
    assert!(want["members"].as_i64().unwrap() > 0 && !orgs.is_empty());
    // Suspended users are left out (Django's ActiveUserManager): the seed must have some.
    assert!(
        count(pool, "SELECT COUNT(*) FROM `user` WHERE suspended_at IS NOT NULL OR suspended_by IS NOT NULL").await > 0
    );
    // Requested, rejected and inactive groups are not counted: the seed must have some.
    assert!(count(pool, "SELECT COUNT(*) FROM interest_group WHERE status <> 'active'").await > 0);
    let res = t.get("public/global-count/", Some("not-a-token")).await;
    assert_eq!(res.ok(), &want);
    let body = std::str::from_utf8(&res.bytes).unwrap();
    assert!(body.contains(r#"{"members":"#) && body.ends_with("}}"), "{body}");
    // Served from the cache the second time: the same bytes.
    assert_eq!(t.get("public/global-count/", None).await.bytes, res.bytes);
}

#[tokio::test]
async fn ig_names_are_the_active_groups_by_name() {
    // Group tests add and activate groups; hold their lock while comparing.
    let _groups = crate::groups::serial().await;
    let Some(t) = TestApp::start().await else { return };
    let names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM interest_group WHERE status = 'active' ORDER BY name, id")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_ne!(names.len(), 0, "mu_test has active groups");
    let want: Vec<Value> = names.iter().map(|n| json!({"name": n})).collect();
    assert_eq!(t.get("public/list-ig/", None).await.ok(), &json!(want));
}

#[tokio::test]
async fn levels_list_open_tasks_per_level() {
    let Some(t) = TestApp::start().await else { return };
    let levels: Vec<(String, String)> =
        sqlx::query_as("SELECT id, name FROM level ORDER BY level_order, id").fetch_all(&t.pool).await.unwrap();
    let res = t.get("public/list/levels/", None).await;
    let got = res.ok().as_array().unwrap();
    assert_eq!(got.len(), levels.len());
    let mut listed = 0;
    for ((id, name), level) in levels.iter().zip(got) {
        assert_eq!(&level["name"], name);
        assert_eq!(level.as_object().unwrap().len(), 2, "{level}");
        let titles: Vec<String> = sqlx::query_scalar(
            "SELECT title FROM task_list WHERE level_id = ? AND active = 1 AND is_deleted = 0 ORDER BY id",
        )
        .bind(id)
        .fetch_all(&t.pool)
        .await
        .unwrap();
        let tasks = level["tasks"].as_array().unwrap();
        let got_titles: Vec<&str> = tasks.iter().map(|t| t["task_name"].as_str().unwrap()).collect();
        assert_eq!(got_titles, titles, "{name}");
        for task in tasks {
            assert_eq!(task["completed"], false);
            assert_eq!(task["active"], true);
            assert!(task["interest_group"].is_object() && task["submission_channel"].is_object());
        }
        listed += tasks.len();
    }
    assert!(listed > 0, "mu_test has levelled tasks");
    let deleted =
        count(&t.pool, "SELECT COUNT(*) FROM task_list WHERE level_id IS NOT NULL AND active = 1 AND is_deleted = 1")
            .await;
    let open = count(&t.pool, "SELECT COUNT(*) FROM task_list WHERE level_id IS NOT NULL AND active = 1").await;
    assert_eq!(i64::try_from(listed).unwrap(), open - deleted, "W1-B36: deleted tasks are not listed");
}

#[tokio::test]
async fn profile_pic_by_muid() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let with = pick(&pending.pool, "1 = 1", 310).await;
    let without = pick(&pending.pool, "1 = 1", 311).await;
    put_picture(&pending.media, "profile", &with.id);
    let t = pending.start().await;
    let res = t.get(&format!("public/profile-pic/{}/", with.muid), None).await;
    assert_eq!(res.ok(), &json!({"image": format!("http://media.test/muback-media/user/profile/{}.png", with.id)}));
    let res = t.get(&format!("public/profile-pic/{}/", without.muid), None).await;
    assert_eq!(res.ok(), &json!({"image": null}));
    t.get("public/profile-pic/nobody@nowhere/", None).await.assert_bad("User not found");
}

#[tokio::test]
async fn gta_sandshore_groups_the_fetched_counts() {
    let Some(t) = TestApp::start().await else { return };
    let res = t.get("public/gta-sandshore/", None).await;
    let raw = std::str::from_utf8(&res.bytes).unwrap();
    assert_eq!(res.ok(), &json!({"cettrivandrum": 5, "mec": 1}));
    assert!(raw.contains(r#""response":{"cettrivandrum":5,"mec":1}"#), "first-seen order: {raw}");
}
