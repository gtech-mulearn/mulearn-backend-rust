//! A learner's push settings.

use serde_json::{Value, json};

use super::{DEVICELESS, PUSH, forget, forget_tokens};
use crate::common::{Pending, pick, token};

/// `user`'s stored quiet hours, if they have a row.
async fn stored_hours(pool: &sqlx::MySqlPool, user: &str) -> Option<(i16, i16)> {
    sqlx::query_as("SELECT quiet_start, quiet_end FROM user_push_preference WHERE user_id = ?")
        .bind(user)
        .fetch_optional(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn settings_default_to_the_config_and_save_typed_values() {
    let _push = PUSH.lock().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let t = p.start().await;
    forget_tokens(&t.pool).await;
    let a = pick(&t.pool, DEVICELESS, 5).await;
    forget(&t.pool, &[&a]).await;
    sqlx::query("DELETE FROM push_config").execute(&t.pool).await.unwrap();
    let ta = token(&a);
    let defaults = json!({"push_enabled": true, "engagement_enabled": true, "muted_categories": [],
                          "quiet_start": 22, "quiet_end": 8, "timezone": "Asia/Kolkata", "quiet_hours_enabled": true});
    assert_eq!(t.get("push/preferences/", Some(&ta)).await.ok(), &defaults);

    for (body, message) in [
        (json!({"push_enabled": "false"}), "push_enabled must be true or false."),
        (json!({"muted_categories": "KARMA"}), "muted_categories must be a list of category names."),
        (json!({"muted_categories": ["A", 1]}), "muted_categories must be a list of category names."),
        (json!({"quiet_start": true}), "quiet_start must be an hour from 0 to 23."),
        (json!({"quiet_end": 24}), "quiet_end must be an hour from 0 to 23."),
        (json!({"timezone": 5}), "timezone must be an IANA name like Asia/Kolkata."),
        (json!({"timezone": "Mars/Base"}), "timezone must be an IANA name like Asia/Kolkata."),
    ] {
        t.json("PATCH", "push/preferences/", Some(&ta), &body).await.assert_bad(message);
    }
    let none: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_push_preference WHERE user_id = ?")
        .bind(&a.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(none, 0, "a refused change writes nothing");

    let res = t
        .json(
            "PATCH",
            "push/preferences/",
            Some(&ta),
            &json!({"engagement_enabled": false, "muted_categories": ["TASK", "KARMA", "TASK"], "quiet_start": 0,
                      "timezone": "Europe/London"}),
        )
        .await;
    let saved = json!({"push_enabled": true, "engagement_enabled": false, "muted_categories": ["KARMA", "TASK"],
                       "quiet_start": 0, "quiet_end": 8, "timezone": "Europe/London", "quiet_hours_enabled": true});
    assert_eq!(res.ok(), &saved);
    assert_eq!(res.general(), Some("Notification settings saved."));
    assert_eq!(t.get("push/preferences/", Some(&ta)).await.ok(), &saved);
    forget(&t.pool, &[&a]).await;
}

/// `quiet_hours_enabled` (Django PR #3538): derived from the stored hours,
/// never a column of its own.
#[tokio::test]
async fn the_quiet_hours_switch_stores_hours() {
    let _push = PUSH.lock().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let t = p.start().await;
    forget_tokens(&t.pool).await;
    let a = pick(&t.pool, DEVICELESS, 6).await;
    forget(&t.pool, &[&a]).await;
    sqlx::query("DELETE FROM push_config").execute(&t.pool).await.unwrap();
    let ta = token(&a);
    let patch = |body: Value| {
        let (t, ta) = (&t, &ta);
        async move { t.json("PATCH", "push/preferences/", Some(ta), &body).await }
    };
    for (body, message) in [
        (json!({"quiet_hours_enabled": "no"}), "quiet_hours_enabled must be true or false."),
        (json!({"quiet_hours_enabled": null, "quiet_end": 99}), "quiet_hours_enabled must be true or false."),
        (
            json!({"quiet_hours_enabled": true, "quiet_start": 4, "quiet_end": 4}),
            "Quiet hours need different start and end hours.",
        ),
    ] {
        patch(body).await.assert_bad(message);
    }
    assert_eq!(stored_hours(&t.pool, &a.id).await, None, "a refused change writes nothing");

    patch(json!({"quiet_start": 23, "quiet_end": 7})).await.ok();
    let off = patch(json!({"quiet_hours_enabled": false})).await;
    assert_eq!((off.ok()["quiet_start"].clone(), off.ok()["quiet_hours_enabled"].clone()), (json!(23), json!(false)));
    assert_eq!(off.general(), Some("Notification settings saved."));
    assert_eq!(stored_hours(&t.pool, &a.id).await, Some((23, 23)), "off keeps the start hour");
    assert_eq!(t.get("push/preferences/", Some(&ta)).await.ok()["quiet_hours_enabled"], json!(false));
    let keys: Vec<String> = off.ok().as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys.last().map(String::as_str), Some("quiet_hours_enabled"), "the last key");

    // Back on: the global default hours, as stored in the push settings.
    sqlx::query("INSERT INTO push_config (`key`, value, updated_by, updated_at) VALUES ('global', CAST(? AS JSON), ?, UTC_TIMESTAMP(6))")
        .bind(json!({"default_quiet_start": 21, "default_quiet_end": 6}).to_string())
        .bind(&a.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let on = patch(json!({"quiet_hours_enabled": true})).await;
    assert_eq!(on.ok()["quiet_hours_enabled"], json!(true));
    assert_eq!(stored_hours(&t.pool, &a.id).await, Some((21, 6)));
    patch(json!({"quiet_start": 20, "quiet_end": 5, "quiet_hours_enabled": true})).await.ok();
    assert_eq!(stored_hours(&t.pool, &a.id).await, Some((20, 5)), "hours sent with the switch win");
    patch(json!({"quiet_hours_enabled": true})).await.ok();
    assert_eq!(stored_hours(&t.pool, &a.id).await, Some((20, 5)), "different hours are kept");
    let mixed = patch(json!({"quiet_hours_enabled": false, "push_enabled": false})).await;
    assert_eq!(mixed.ok()["push_enabled"], json!(false));
    assert_eq!(stored_hours(&t.pool, &a.id).await, Some((20, 20)));
    sqlx::query("DELETE FROM push_config").execute(&t.pool).await.unwrap();
    forget(&t.pool, &[&a]).await;
}
