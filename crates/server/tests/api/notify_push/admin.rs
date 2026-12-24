//! The push settings, the stats and the audience picker.

use axum::http::StatusCode;
use platform::django_cache::DjangoCache;
use serde_json::{Value, json};

use super::PUSH;
use crate::common::{Res, form_encode};
use crate::notify_team::Team;

/// The Django cache key the Python engine keeps the settings under.
const CACHE_KEY: &str = "push:config:v1";

async fn config_rows(pool: &sqlx::MySqlPool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT `key`, updated_by FROM push_config ORDER BY `key`").fetch_all(pool).await.unwrap()
}

#[tokio::test]
async fn settings_are_read_by_the_team_and_changed_by_admins() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(8).await else { return };
    let pool = &team.t.pool;
    sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
    let path = "push/admin/config/";
    assert_eq!(team.t.get(path, Some(&team.plain_token)).await.status, StatusCode::FORBIDDEN);
    let got = team.t.get(path, Some(&team.holder_token)).await;
    let cfg = got.ok();
    assert!(cfg["configured"].is_boolean());
    assert_eq!((&cfg["global"]["daily_cap"], &cfg["global"]["default_timezone"]), (&json!(6), &json!("Asia/Kolkata")));
    assert_eq!(cfg["types"].as_object().unwrap().len(), 43, "push-eligible types only");
    assert_eq!(cfg["rules"]["COMEBACK"]["enabled"], json!(true));

    let change = json!({"global": {"daily_cap": 3, "kill_switch": true}, "types": {"KARMA_AWARDED": false}});
    assert_eq!(team.holder("PATCH", path, &change).await.status, StatusCode::FORBIDDEN, "Admins only");
    let mut bad = change.clone();
    bad["types"]["ADMIN_BROADCAST"] = json!(true);
    team.admin("PATCH", path, &bad).await.assert_bad("ADMIN_BROADCAST is not a notification type that can push.");
    team.admin("PATCH", path, &json!({"global": {"daily_cap": true}}))
        .await
        .assert_bad("daily_cap must be a whole number from 0 to 50.");
    assert!(config_rows(pool).await.is_empty(), "a refused change writes nothing (W2-NTF-12)");

    let cache = DjangoCache::connect(Some("redis://127.0.0.1:6390/1")).await.unwrap();
    cache.set_int("test", CACHE_KEY, 1, 60).await;
    let res = team.admin("PATCH", path, &change).await;
    let cfg = res.ok();
    assert_eq!((&cfg["global"]["daily_cap"], &cfg["global"]["kill_switch"]), (&json!(3), &json!(true)));
    assert_eq!((&cfg["global"]["chunk_size"], &cfg["types"]["KARMA_AWARDED"]), (&json!(1000), &json!(false)));
    let rows = config_rows(pool).await;
    assert_eq!(rows, [("global".into(), team.admin.id.clone()), ("types".into(), team.admin.id.clone())]);
    assert_eq!(cache.get_int("test", CACHE_KEY).await, None, "Django's cached copy is dropped");
    let (_, _, old, new) = team.last_log("config", "PUSH_CONFIG_UPDATE").await.unwrap();
    assert_eq!((&old["global"], &new["global"]), (&json!({}), &json!({"daily_cap": 3, "kill_switch": true})));
    let logged = team.log_count("config").await;
    team.admin("PATCH", path, &change).await.ok();
    assert_eq!(team.log_count("config").await, logged, "an unchanged save is not logged");
    sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
}

/// `GET push/admin/stats/{q}` as the capability holder.
async fn stats(team: &Team, q: &str) -> Res {
    team.t.get(&format!("push/admin/stats/{q}"), Some(&team.holder_token)).await
}

/// `GET push/admin/audience-options/?{q}` as the capability holder.
async fn picker(team: &Team, q: &str) -> Res {
    team.t.get(&format!("push/admin/audience-options/?{q}"), Some(&team.holder_token)).await
}

/// The stats answer with only this test's rows and variants (the seed may
/// hold deliveries of its own).
fn ours(answer: &Value) -> Value {
    let mut out = answer.clone();
    let keep = |key: &str, field: &str, value: &str| {
        let list = answer[key].as_array().unwrap().iter().filter(|r| r[field] == value).cloned();
        Value::Array(list.collect())
    };
    out["rows"] = keep("rows", "kind", "TEST_STATS");
    out["variants"] = keep("variants", "variant", "test_stats");
    out
}

/// Adds a delivery row for `user`, `days_ago` days back.
async fn delivery(
    pool: &sqlx::MySqlPool,
    user: &str,
    key: &str,
    status: &str,
    variant: Option<&str>,
    opened: bool,
    days_ago: i64,
) {
    sqlx::query(
        "INSERT INTO push_delivery_log (id, user_id, source, kind, variant, dedupe_key, status, title, body, opened_at,
         created_at) VALUES (UUID(), ?, 'event', 'TEST_STATS', ?, ?, ?, 't', 'b', IF(?, UTC_TIMESTAMP(6), NULL),
         UTC_TIMESTAMP(6) - INTERVAL ? DAY)",
    )
    .bind(user)
    .bind(variant)
    .bind(key)
    .bind(status)
    .bind(opened)
    .bind(days_ago)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn stats_count_recent_deliveries_and_keep_the_answer_a_minute() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(10).await else { return };
    let pool = &team.t.pool;
    let me = team.holder.id.as_str();
    sqlx::query("DELETE FROM push_delivery_log WHERE user_id = ?").bind(me).execute(pool).await.unwrap();
    delivery(pool, me, "s1", "sent", Some("test_stats"), true, 0).await;
    delivery(pool, me, "s2", "sent", Some("test_stats"), false, 1).await;
    delivery(pool, me, "f1", "failed", None, false, 2).await;
    delivery(pool, me, "old", "sent", Some("test_stats"), true, 100).await;
    assert_eq!(team.t.get("push/admin/stats/", Some(&team.plain_token)).await.status, StatusCode::FORBIDDEN);
    stats(&team, "?days=week").await.assert_bad("days must be a whole number.");

    let (devices, users): (i64, i64) =
        sqlx::query_as("SELECT COUNT(id), COUNT(DISTINCT user_id) FROM user_push_device WHERE is_active = 1")
            .fetch_one(pool)
            .await
            .unwrap();
    let res = stats(&team, "?days=200").await;
    assert_eq!(
        &ours(res.ok()),
        &json!({
            "days": 90,
            "devices": {"devices": devices, "users": users},
            "rows": [
                {"source": "event", "kind": "TEST_STATS", "status": "failed", "n": 1, "opened": 0},
                {"source": "event", "kind": "TEST_STATS", "status": "sent", "n": 2, "opened": 1},
            ],
            "variants": [{"variant": "test_stats", "sent": 2, "opened": 1}],
        })
    );
    assert_eq!(stats(&team, "").await.ok()["days"], 14);
    delivery(pool, me, "s3", "sent", None, false, 0).await;
    assert_eq!(ours(stats(&team, "?days=90").await.ok())["rows"][1]["n"], 2, "kept for a minute (W2-NTF-16)");
    assert_eq!(ours(stats(&team, "?days=89").await.ok())["rows"][1]["n"], 3);
    sqlx::query("DELETE FROM push_delivery_log WHERE user_id = ?").bind(me).execute(pool).await.unwrap();
}

#[tokio::test]
async fn the_picker_pages_and_matches_muids_by_prefix() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(12).await else { return };
    let pool = &team.t.pool;
    picker(&team, "type=people").await.assert_bad("type must be one of roles, igs, colleges, muids.");

    let titles: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT title FROM role ORDER BY title LIMIT 3").fetch_all(pool).await.unwrap();
    let res = picker(&team, "type=roles&perPage=2&pageIndex=x").await;
    let page = res.ok();
    let ids: Vec<&str> = page["options"].as_array().unwrap().iter().map(|o| o["id"].as_str().unwrap()).collect();
    assert_eq!(ids, titles[..2]);
    assert_eq!(
        page["pagination"],
        json!({"pageIndex": 1, "perPage": 2, "hasNext": titles.len() > 2, "nextCursor": null})
    );

    let college: Option<(String, String, String)> = sqlx::query_as(
        "SELECT id, title, code FROM organization WHERE org_type = 'College' AND code <> '' ORDER BY id LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .unwrap();
    if let Some((id, title, code)) = college {
        let res = picker(&team, &format!("type=colleges&search={code}&perPage=50")).await;
        let found = res.ok()["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o == &json!({"id": id, "label": format!("{title} ({code})")}));
        assert!(found, "{}", res.json);
    }

    let me = &team.holder;
    let name: Option<String> =
        sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?").bind(&me.id).fetch_one(pool).await.unwrap();
    let res = picker(&team, &format!("type=muids&search={}", form_encode(&me.muid))).await;
    let first = &res.ok()["options"][0];
    let label = name.filter(|n| !n.is_empty()).map_or_else(|| me.muid.clone(), |n| format!("{n} ({})", me.muid));
    assert_eq!(first, &json!({"id": me.muid, "label": label}));
    let middle: String = me.muid.chars().skip(1).take(2).collect();
    let res = picker(&team, &format!("type=muids&perPage=50&search={}", form_encode(&middle))).await;
    let ids: Vec<Value> = res.ok()["options"].as_array().unwrap().iter().map(|o| o["id"].clone()).collect();
    assert!(ids.iter().all(|id| id.as_str().unwrap().to_lowercase().starts_with(&middle.to_lowercase())), "W2-NTF-17");

    let one = picker(&team, "type=muids&perPage=1").await;
    let cursor = one.ok()["pagination"]["nextCursor"].as_str().unwrap().to_owned();
    assert_eq!(one.ok()["options"][0]["id"], json!(cursor));
    let next = picker(&team, &format!("type=muids&perPage=1&after={}", form_encode(&cursor))).await;
    let after = next.ok()["options"][0]["id"].as_str().unwrap().to_owned();
    let expected: String = sqlx::query_scalar(
        "SELECT muid FROM `user` u WHERE muid > ? AND muid <> '' AND u.suspended_at IS NULL AND u.suspended_by IS NULL
         ORDER BY muid LIMIT 1",
    )
    .bind(&cursor)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(after, expected);
    let suspended: Option<String> =
        sqlx::query_scalar("SELECT muid FROM `user` WHERE suspended_at IS NOT NULL AND muid <> '' LIMIT 1")
            .fetch_optional(pool)
            .await
            .unwrap();
    if let Some(muid) = suspended {
        let res = picker(&team, &format!("type=muids&perPage=50&search={}", form_encode(&muid))).await;
        assert!(res.ok()["options"].as_array().unwrap().iter().all(|o| o["id"] != json!(muid)), "W2-NTF-13");
    }
}

/// Eight first saves of one section at once each keep their key: the save
/// makes the section's row before it locks it (W2-NTF-37). A save that
/// changes nothing leaves no row behind.
#[tokio::test]
async fn first_saves_of_a_section_at_once_lose_nothing() {
    const KEYS: [(&str, i64); 8] = [
        ("daily_cap", 3),
        ("engagement_daily_cap", 2),
        ("max_per_minute", 120),
        ("default_quiet_start", 21),
        ("default_quiet_end", 7),
        ("nudge_window_start", 9),
        ("nudge_window_end", 19),
        ("fatigue_lookback_days", 10),
    ];
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(8).await else { return };
    let pool = &team.t.pool;
    let path = "push/admin/config/";
    for round in 0..3 {
        sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
        let team = &team;
        let saves = KEYS.map(|(k, v)| {
            let body = json!({"global": {k: v}});
            async move { team.admin("PATCH", path, &body).await }
        });
        for res in futures_util::future::join_all(saves).await {
            res.ok();
        }
        let stored: String = sqlx::query_scalar("SELECT CAST(value AS CHAR) FROM push_config WHERE `key` = 'global'")
            .fetch_one(pool)
            .await
            .unwrap();
        let stored: Value = serde_json::from_str(&stored).unwrap();
        let want: serde_json::Map<String, Value> = KEYS.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect();
        assert_eq!(stored, Value::Object(want), "round {round}");
    }
    sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
    team.admin("PATCH", path, &json!({"global": {}, "types": {}})).await.ok();
    assert!(config_rows(pool).await.is_empty(), "an empty save keeps no row");
    sqlx::query(
        "INSERT INTO push_config (`key`, value, updated_by, updated_at) VALUES ('types', '{}', ?, UTC_TIMESTAMP())",
    )
    .bind(&team.admin.id)
    .execute(pool)
    .await
    .unwrap();
    team.admin("PATCH", path, &json!({"types": {}})).await.ok();
    assert_eq!(config_rows(pool).await.len(), 1, "an empty section saved earlier stays");
    sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
}
