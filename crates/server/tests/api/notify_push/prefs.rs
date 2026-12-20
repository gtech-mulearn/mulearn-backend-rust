//! A learner's push settings.

use serde_json::json;

use super::{DEVICELESS, PUSH, forget, forget_tokens};
use crate::common::{Pending, pick, token};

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
                          "quiet_start": 22, "quiet_end": 8, "timezone": "Asia/Kolkata"});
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
                       "quiet_start": 0, "quiet_end": 8, "timezone": "Europe/London"});
    assert_eq!(res.ok(), &saved);
    assert_eq!(res.general(), Some("Notification settings saved."));
    assert_eq!(t.get("push/preferences/", Some(&ta)).await.ok(), &saved);
    forget(&t.pool, &[&a]).await;
}
