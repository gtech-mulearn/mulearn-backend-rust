//! Sending an announcement to everyone, its limits, and the activity log.

use axum::http::StatusCode;
use chrono::{Duration, NaiveDateTime, Utc};
use serde_json::{Value, json};

use super::Team;

/// Removes the holder's logged sends, so the limits start from zero.
async fn forget_sends(team: &Team) {
    sqlx::query("DELETE FROM system_action_log WHERE actor_user_id = ? AND action_type = 'NOTIF_BROADCAST_SEND'")
        .bind(&team.holder.id)
        .execute(&team.t.pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn send_writes_one_global_row_and_logs_the_audience() {
    let _all = crate::common::every_account().await;
    let Some(team) = Team::start(6).await else { return };
    forget_sends(&team).await;
    let holder = &team;
    let send = |body: Value| async move { holder.holder("POST", "notification/admin/broadcast/", &body).await };

    let bad = send(json!({"title": "t", "description": "d", "redirect_url": format!("/{}", "a".repeat(100)),
                          "expires_in_days": 91}))
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        bad.json["message"]["general"][0],
        json!({
            "redirect_url": ["Ensure this field has no more than 100 characters."],
            "expires_in_days": ["Ensure this value is less than or equal to 90."],
        }),
        "the column holds 100 (W2-NTF-3)"
    );
    let bad = send(json!({"title": "t", "description": "d", "redirect_url": "data:text/html,hi"})).await;
    assert_eq!(
        bad.json["message"]["general"][0]["redirect_url"][0],
        "Enter an https:// link or an app path starting with /."
    );

    let before = Utc::now().naive_utc() - Duration::seconds(1);
    let res =
        send(json!({"title": "Big news", "description": "Read it", "redirect_url": "https://forms.example.com/x",
                          "expires_in_days": "3"}))
        .await;
    res.ok();
    assert_eq!(res.general(), Some("Broadcast dispatched successfully."));
    let row: (String, String, String, String, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime) =
        sqlx::query_as(
            "SELECT id, notif_type, category, CAST(target_type AS CHAR), url, actor_id, created_at, expires_at
         FROM broadcast_notification WHERE created_by = ? AND notif_type = 'ADMIN_BROADCAST'",
        )
        .bind(&team.holder.id)
        .fetch_one(&team.t.pool)
        .await
        .unwrap();
    assert_eq!((row.1.as_str(), row.2.as_str(), row.3.as_str()), ("ADMIN_BROADCAST", "ADMIN", "global"));
    assert_eq!(
        (row.4.as_deref(), row.5.as_deref()),
        (Some("https://forms.example.com/x"), Some(team.holder.id.as_str()))
    );
    assert!(row.6 >= before && row.7 - row.6 >= Duration::days(3) - Duration::seconds(1));
    let id = crate::notify_feed::shown(&row.0);
    let (action, remarks, _, new) = team.last_log(&id, "NOTIF_BROADCAST_SEND").await.unwrap();
    assert_eq!(action, "NOTIF_BROADCAST_SEND");
    let active: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM `user` WHERE suspended_at IS NULL AND suspended_by IS NULL")
            .fetch_one(&team.t.pool)
            .await
            .unwrap();
    assert_eq!(new["_audit"]["audience_size"], json!(active - 1), "everyone but the sender");
    assert_eq!(remarks, Some(format!("{} people", notify::team::audit::thousands(active - 1))));
    assert_eq!(new["expires_in_days"], 3);

    let again = send(json!({"title": "Big news", "description": "Read it"})).await;
    again.assert_bad("This announcement was sent a moment ago");
    for n in 0..4 {
        let res = send(json!({"title": format!("More {n}"), "description": "d"})).await;
        res.ok();
    }
    send(json!({"title": "One too many", "description": "d"}))
        .await
        .assert_bad("You can send at most 5 announcements to everyone in 24 hours");

    check_log(&team).await;

    forget_sends(&team).await;
    super::clean(&team.t.pool).await;
}

/// The activity log lists the holder's five sends, and its filters hold.
async fn check_log(team: &Team) {
    let log = team
        .holder(
            "GET",
            &format!("notification/activity-log/?actor={}&action=NOTIF_BROADCAST_SEND", team.holder.muid),
            &json!({}),
        )
        .await;
    let page = log.ok();
    let items = page["data"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(page["pagination"]["count"], 5);
    // One second holds all five sends; the id orders them, so find the first by title.
    let first = items.iter().find(|i| i["title"] == "Big news").expect("the first send is listed");
    assert_eq!(first["label"], "Sent announcement to everyone");
    assert_eq!(first["actor"]["muid"], json!(team.holder.muid));
    assert_eq!(first["audience_label"], "Everyone");
    assert!(first["new_data"].get("_audit").is_none(), "the bookkeeping stays in the log");
    assert!(first["created_at"].as_str().unwrap().ends_with("+00:00"));

    // The sends only: users are picked by offset, so another module's rows may share the holder.
    let today = Utc::now().date_naive();
    let window = format!(
        "notification/activity-log/?action=NOTIF_BROADCAST_SEND&actor={}&from={today}&to={today}",
        team.holder.muid
    );
    assert_eq!(team.holder("GET", &window, &json!({})).await.ok()["pagination"]["count"], 5);
    let past = format!(
        "notification/activity-log/?action=NOTIF_BROADCAST_SEND&actor={}&to={}",
        team.holder.muid,
        today - Duration::days(1)
    );
    assert_eq!(
        team.holder("GET", &past, &json!({})).await.ok()["pagination"]["count"],
        0,
        "to is inclusive of its own day only"
    );
    let open =
        format!("notification/activity-log/?action=NOTIF_BROADCAST_SEND&actor={}&to=9999-12-31", team.holder.muid);
    assert_eq!(team.holder("GET", &open, &json!({})).await.ok()["pagination"]["count"], 5, "no 500 (W2-NTF-31)");
    let upper =
        format!("notification/activity-log/?action=NOTIF_BROADCAST_SEND&actor={}", team.holder.muid.to_uppercase());
    if team.holder.muid != team.holder.muid.to_uppercase() {
        assert_eq!(
            team.holder("GET", &upper, &json!({})).await.ok()["pagination"]["count"],
            0,
            "muids compare exactly"
        );
    }
    team.holder("GET", "notification/activity-log/?action=NOPE", &json!({})).await.assert_bad("Unknown action");
    team.holder("GET", "notification/activity-log/?from=2026-13-01", &json!({}))
        .await
        .assert_bad("Dates must be YYYY-MM-DD");
}
