//! Feature settings (`dashboard/feature/`): the grit meter flag, stored as
//! exactly `"true"`/`"false"`, and the app versions, saved with Django's
//! checks, one audit row per changed value (W4-CAT-8) and Django's cache
//! generation dropped. Each test puts the rows back as they were.

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::settings_lock;
use crate::common::{TestApp, admin, cache, someone, token};

const P: &str = "dashboard/feature";

type Row = (String, String, chrono::NaiveDateTime, chrono::NaiveDateTime);

/// The rows of `keys` as stored.
async fn snapshot(pool: &MySqlPool, keys: &[&str]) -> Vec<Row> {
    platform::sql::fetch_in(
        pool,
        "SELECT `key`, value, created_at, updated_at FROM system_setting WHERE `key` IN ({ids})",
        &[],
        keys,
    )
    .await
    .unwrap()
}

/// Puts the rows of `keys` back to `rows`, and removes the audit rows
/// about them made since the test started.
async fn restore(pool: &MySqlPool, keys: &[&str], rows: &[Row], since: chrono::NaiveDateTime) {
    platform::sql::query_in("DELETE FROM system_setting WHERE `key` IN ({ids})", &[], keys)
        .execute(pool)
        .await
        .unwrap();
    for (k, v, c, u) in rows {
        sqlx::query("INSERT INTO system_setting (`key`, value, created_at, updated_at) VALUES (?, ?, ?, ?)")
            .bind(k)
            .bind(v)
            .bind(c)
            .bind(u)
            .execute(pool)
            .await
            .unwrap();
    }
    let sql = "DELETE FROM system_action_log WHERE entity_name = 'system_setting' AND created_at >= ? AND entity_id IN ({ids})";
    platform::sql::query_in(sql, &[platform::sql::Arg::Time(since)], keys).execute(pool).await.unwrap();
}

/// `(key, old, new)` of the audit rows about `keys` since `since`, by key
/// and then by text: rows of one second have no order of their own.
async fn setting_audits(
    pool: &MySqlPool,
    since: chrono::NaiveDateTime,
    actor: &str,
    keys: &[&str],
) -> Vec<(String, Value, Value)> {
    let sql = "SELECT entity_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR) FROM system_action_log
                WHERE action_type = 'SETTING_UPDATE' AND entity_name = 'system_setting' AND created_at >= ? AND actor_user_id = ?
                  AND entity_id IN ({ids})";
    let args = [platform::sql::Arg::Time(since), platform::sql::Arg::Str(actor.to_owned())];
    let rows: Vec<(String, Option<String>, Option<String>)> =
        platform::sql::fetch_in(pool, sql, &args, keys).await.unwrap();
    let parse = |t: Option<String>| t.map_or(Value::Null, |t| serde_json::from_str(&t).unwrap());
    let mut rows: Vec<_> = rows.into_iter().map(|(k, o, n)| (k, parse(o), parse(n))).collect();
    rows.sort_by_key(|(k, o, n)| (k.clone(), o.to_string(), n.to_string()));
    rows
}

/// A second before now, as the audit rows' `created_at` compares.
fn started() -> chrono::NaiveDateTime {
    chrono::Utc::now().naive_utc() - chrono::Duration::seconds(1)
}

#[tokio::test]
async fn the_grit_flag_is_on_without_a_row_and_stored_exactly() {
    let _lock = settings_lock().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let keys = ["grit_meter_enabled"];
    let (rows, since) = (snapshot(pool, &keys).await, started());
    let by = admin(pool).await;
    let (tok, plain) = (token(&by), token(&someone(pool).await));
    let path = format!("{P}/grit-meter/");
    sqlx::query("DELETE FROM system_setting WHERE `key` = 'grit_meter_enabled'").execute(pool).await.unwrap();
    assert_eq!(t.get(&path, Some(&plain)).await.ok(), &json!({"enabled": true}));
    assert_eq!(t.get(&path, None).await.json["statusCode"], 1000);
    let res = t.json("POST", &path, Some(&plain), &json!({"enabled": false})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));
    for bad in [json!({"enabled": "false"}), json!({"enabled": 0}), json!({}), json!([false])] {
        t.json("POST", &path, Some(&tok), &bad)
            .await
            .assert_bad("Invalid request body. 'enabled' (boolean) is required.");
    }
    let stored = || async {
        sqlx::query_scalar::<_, String>("SELECT value FROM system_setting WHERE `key` = 'grit_meter_enabled'")
            .fetch_one(pool)
            .await
            .unwrap()
    };
    let res = t.json("POST", &path, Some(&tok), &json!({"enabled": false})).await;
    assert_eq!(res.general(), Some("Grit Meter system has been successfully disabled."));
    assert_eq!((res.ok(), stored().await.as_str()), (&json!({"enabled": false}), "false"));
    assert_eq!(t.get(&path, Some(&plain)).await.ok(), &json!({"enabled": false}));
    t.json("POST", &path, Some(&tok), &json!({"enabled": false})).await.ok();
    let res = t.json("POST", &path, Some(&tok), &json!({"enabled": true})).await;
    assert_eq!(res.general(), Some("Grit Meter system has been successfully enabled."));
    assert_eq!(stored().await, "true");
    // Any case reads as on, as the scheduler and Django read it.
    sqlx::query("UPDATE system_setting SET value = 'TRUE' WHERE `key` = 'grit_meter_enabled'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(t.get(&path, Some(&plain)).await.ok(), &json!({"enabled": true}));
    let audits = setting_audits(pool, since, &by.id, &keys).await;
    let want = [
        ("grit_meter_enabled".to_owned(), Value::Null, json!({"value": "false"})),
        ("grit_meter_enabled".to_owned(), json!({"value": "false"}), json!({"value": "true"})),
    ];
    assert_eq!(audits, want, "one row per change, none for a save that changes nothing");
    restore(pool, &keys, &rows, since).await;
}

#[tokio::test]
async fn app_versions_save_checked_changes_and_drop_djangos_generation() {
    let _lock = settings_lock().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let keys = [
        "app_android_latest_version",
        "app_android_min_version",
        "app_android_store_url",
        "app_ios_latest_version",
        "app_ios_min_version",
        "app_ios_store_url",
    ];
    let (rows, since) = (snapshot(pool, &keys).await, started());
    let by = admin(pool).await;
    let (tok, plain) = (token(&by), token(&someone(pool).await));
    let path = format!("{P}/app-version/");
    let public = t.get("app/version/", None).await.ok().clone();
    assert_eq!(t.get(&path, Some(&plain)).await.ok(), &public);
    let res = t.json("POST", &path, Some(&plain), &json!({"ios": {}})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));

    sqlx::query("UPDATE system_setting SET value = '1.2.0' WHERE `key` = 'app_android_latest_version'")
        .execute(pool)
        .await
        .unwrap();
    let res = t
        .json(
            "POST",
            &path,
            Some(&tok),
            &json!({"android": {"min_version": "1.10.0", "store_url": "ftp://x.org"}, "web": 1}),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        res.json["message"],
        json!({
            "general": [
                "Unknown platform: web. Use android or ios.",
                "Android store link must be a link starting with https:// or http://.",
                "Android minimum version (1.10.0) can't be above the latest version (1.2.0).",
            ],
            "android": {
                "store_url": ["Android store link must be a link starting with https:// or http://."],
                "min_version": ["Android minimum version (1.10.0) can't be above the latest version (1.2.0)."],
            },
        })
    );

    // A save: only changed values are written and audited; Django's cached
    // answer moves to a new generation.
    let mut cache = redis::Client::open(cache()).unwrap().get_multiplexed_async_connection().await.unwrap();
    let generation = platform::django_cache::DjangoCache::key("app:version:generation");
    let _: () = redis::cmd("SET").arg(&generation).arg("old").query_async(&mut cache).await.unwrap();
    sqlx::query("DELETE FROM system_setting WHERE `key` = 'app_ios_store_url'").execute(pool).await.unwrap();
    let body = json!({"android": {"min_version": " 1.1.0 ", "latest_version": "1.2.0"}, "ios": {"store_url": "https://apps.apple.com/app/x"}});
    let res = t.json("POST", &path, Some(&tok), &body).await;
    assert_eq!(res.general(), Some("Mobile app versions saved."), "{}", res.json);
    let saved = res.ok().clone();
    assert_eq!(
        (saved["android"]["min_version"].clone(), saved["ios"]["store_url"].clone()),
        (json!("1.1.0"), json!("https://apps.apple.com/app/x"))
    );
    assert_eq!(t.get("app/version/", None).await.ok(), &saved, "the public read shows it at once");
    let left: i64 = redis::cmd("EXISTS").arg(&generation).query_async(&mut cache).await.unwrap();
    assert_eq!(left, 0);
    let stored: i64 = platform::sql::fetch_in::<(String,), _>(
        pool,
        "SELECT `key` FROM system_setting WHERE `key` IN ({ids})",
        &[],
        &keys,
    )
    .await
    .unwrap()
    .len()
    .try_into()
    .unwrap();
    assert_eq!(stored, 6, "every key has a row");
    let old_min = public["android"]["min_version"].clone();
    let mut want =
        vec![("app_ios_store_url".to_owned(), json!({"value": ""}), json!({"value": "https://apps.apple.com/app/x"}))];
    if old_min != "1.1.0" {
        want.insert(0, ("app_android_min_version".to_owned(), json!({"value": old_min}), json!({"value": "1.1.0"})));
    }
    assert_eq!(setting_audits(pool, since, &by.id, &keys).await, want);
    restore(pool, &keys, &rows, since).await;
}
