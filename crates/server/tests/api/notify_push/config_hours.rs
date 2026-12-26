//! The push settings' `limits` and the hours a change may leave (Django PR
//! #3538).

use serde_json::{Value, json};

use super::PUSH;
use crate::notify_team::Team;

const PATH: &str = "push/admin/config/";

/// The stored `global` row, `{}` without one.
async fn stored(team: &Team) -> Value {
    let row: Option<String> = sqlx::query_scalar("SELECT CAST(value AS CHAR) FROM push_config WHERE `key` = 'global'")
        .fetch_optional(&team.t.pool)
        .await
        .unwrap();
    row.map_or_else(|| json!({}), |v| serde_json::from_str(&v).unwrap())
}

async fn patch(team: &Team, global: Value) -> crate::common::Res {
    team.admin("PATCH", PATH, &json!({"global": global})).await
}

#[tokio::test]
async fn limits_are_the_ranges_patch_checks() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(8).await else { return };
    sqlx::query("DELETE FROM push_config").execute(&team.t.pool).await.unwrap();
    let got = team.t.get(PATH, Some(&team.holder_token)).await;
    let cfg = got.ok();
    let keys: Vec<&String> = cfg.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["configured", "global", "rules", "types", "limits"]);
    let limits = cfg["limits"].as_object().unwrap();
    let names: Vec<&String> = limits.keys().collect();
    assert_eq!(
        names,
        [
            "daily_cap",
            "engagement_daily_cap",
            "max_per_minute",
            "default_quiet_start",
            "default_quiet_end",
            "nudge_window_start",
            "nudge_window_end",
            "fatigue_lookback_days",
            "max_backoff_days",
            "chunk_size"
        ]
    );
    assert_eq!((&limits["daily_cap"], &limits["nudge_window_end"]), (&json!([0, 50]), &json!([1, 24])));
    assert!(names.iter().all(|n| cfg["global"].get(n.as_str()).is_some()), "every limit names a setting");
    let [lo, hi] = [0, 1].map(|i| limits["max_per_minute"][i].as_i64().unwrap());
    patch(&team, json!({"max_per_minute": hi})).await.ok();
    let over = patch(&team, json!({"max_per_minute": hi + 1})).await;
    over.assert_bad(&format!("max_per_minute must be a whole number from {lo} to {hi}."));
    assert_eq!(patch(&team, json!({"daily_cap": 2})).await.ok()["limits"], cfg["limits"], "PATCH answers as GET");
    sqlx::query("DELETE FROM push_config").execute(&team.t.pool).await.unwrap();
}

#[tokio::test]
async fn saved_hours_stay_usable() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(8).await else { return };
    let pool = &team.t.pool;
    sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
    let quiet = "Default quiet hours need different start and end hours.";
    let window = "The reminder window must end after it starts.";
    patch(&team, json!({"default_quiet_start": 8})).await.assert_bad(quiet);
    patch(&team, json!({"nudge_window_end": 10})).await.assert_bad(window);
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_config").fetch_one(pool).await.unwrap();
    assert_eq!(rows, 0, "nothing written, not even the empty row the lock needs");
    // Django checks the hours before the rules, so their message wins.
    let both = json!({"global": {"nudge_window_end": 10}, "rules": {"NOPE": {}}});
    team.admin("PATCH", PATH, &both).await.assert_bad(window);
    let rule_only = json!({"global": {"nudge_window_end": 12}, "rules": {"NOPE": {}}});
    team.admin("PATCH", PATH, &rule_only).await.assert_bad("Unknown rule: NOPE.");

    let res = patch(&team, json!({"default_quiet_start": 8, "default_quiet_end": 22})).await;
    assert_eq!(res.ok()["global"]["default_quiet_start"], json!(8), "both ends move together");
    patch(&team, json!({"nudge_window_start": 23, "nudge_window_end": 24})).await.ok();
    patch(&team, json!({"nudge_window_start": 6, "nudge_window_end": 9})).await.ok();
    patch(&team, json!({"nudge_window_start": 9})).await.assert_bad(window);
    assert_eq!(stored(&team).await["nudge_window_start"], json!(6), "checked against what is saved");

    // A row saved before the check, with equal quiet hours, takes changes
    // that leave the hours alone.
    sqlx::query("UPDATE push_config SET value = CAST(? AS JSON) WHERE `key` = 'global'")
        .bind(json!({"default_quiet_start": 8}).to_string())
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(patch(&team, json!({"daily_cap": 5})).await.ok()["global"]["daily_cap"], json!(5));
    patch(&team, json!({"default_quiet_end": 8})).await.assert_bad(quiet);
    sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
}

/// Two admins each move one end of a pair at once. Each change alone leaves
/// usable hours, both together would not: the check on the locked row
/// refuses the second (W2-NTF-12, Django PR #3538).
#[tokio::test]
async fn racing_changes_never_leave_unusable_hours() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(8).await else { return };
    let pool = &team.t.pool;
    let cases = [
        (json!({"default_quiet_start": 21, "default_quiet_end": 7}), "default_quiet_start", 9, "default_quiet_end", 9),
        (json!({"nudge_window_start": 6, "nudge_window_end": 9}), "nudge_window_start", 8, "nudge_window_end", 7),
    ];
    for (round, (start, a_key, a, b_key, b)) in cases.iter().cycle().take(6).enumerate() {
        sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
        patch(&team, start.clone()).await.ok();
        let (left, right) = tokio::join!(patch(&team, json!({*a_key: a})), patch(&team, json!({*b_key: b})));
        let passed = [&left, &right].iter().filter(|r| r.status == 200).count();
        assert_eq!(passed, 1, "round {round}: one change lands, the other is refused");
        let g = stored(&team).await;
        let usable = if *a_key == "default_quiet_start" {
            g[*a_key] != g[*b_key]
        } else {
            g[*a_key].as_i64() < g[*b_key].as_i64()
        };
        assert!(usable, "round {round}: stored {g}");
    }
    sqlx::query("DELETE FROM push_config").execute(pool).await.unwrap();
}
