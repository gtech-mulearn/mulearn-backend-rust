//! Team campaigns: saving, counting the audience, listing and cancelling
//! (sending: `sending.rs`).

use axum::http::StatusCode;
use chrono::{Duration, NaiveDateTime, Timelike, Utc};
use serde_json::{Value, json};

use super::{PUSH, fcm, forget_tokens};
use crate::notify_team::Team;

/// Removes the holder's campaigns and devices, and every test token.
async fn clear(team: &Team) {
    for sql in ["DELETE FROM push_campaign WHERE created_by = ?", "DELETE FROM user_push_device WHERE user_id = ?"] {
        sqlx::query(sql).bind(&team.holder.id).execute(&team.t.pool).await.unwrap();
    }
    forget_tokens(&team.t.pool).await;
}

/// Gives `user` a device with `token`.
async fn add_device(team: &Team, user: &str, token: &str, active: bool) {
    sqlx::query(
        "INSERT INTO user_push_device (id, user_id, token, platform, is_active, failure_count, last_seen_at, created_at,
         updated_at) VALUES (UUID(), ?, ?, 'android', ?, 0, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(user)
    .bind(token)
    .bind(active)
    .execute(&team.t.pool)
    .await
    .unwrap();
}

/// Devices for an audience of muids: the holder's active one (named
/// twice), another user's inactive one and, when the seed has one, a
/// suspended account's active one. Only the holder counts (W2-NTF-13).
async fn audience(team: &Team) -> Vec<String> {
    let pool = &team.t.pool;
    add_device(team, &team.holder.id, &fcm("campaign"), true).await;
    let plain: (String, String) = sqlx::query_as(
        "SELECT u.id, u.muid FROM `user` u WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL AND u.id <> ?
         AND NOT EXISTS (SELECT 1 FROM user_push_device d WHERE d.user_id = u.id) ORDER BY u.id LIMIT 1",
    )
    .bind(&team.holder.id)
    .fetch_one(pool)
    .await
    .unwrap();
    add_device(team, &plain.0, &fcm("campaign-off"), false).await;
    let suspended: Option<(String, String)> =
        sqlx::query_as("SELECT id, muid FROM `user` WHERE suspended_at IS NOT NULL AND muid <> '' ORDER BY id LIMIT 1")
            .fetch_optional(pool)
            .await
            .unwrap();
    let mut muids = vec![team.holder.muid.clone(), team.holder.muid.clone(), plain.1.clone()];
    if let Some((id, muid)) = &suspended {
        add_device(team, id, &fcm("campaign-suspended"), true).await;
        muids.push(muid.clone());
    }
    muids
}

#[tokio::test]
async fn campaigns_are_checked_counted_listed_and_cancelled() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(14).await else { return };
    let pool = &team.t.pool;
    clear(&team).await;
    let path = "push/admin/campaigns/";
    assert_eq!(team.t.get(path, Some(&team.plain_token)).await.status, StatusCode::FORBIDDEN);
    for (body, message) in [
        (json!({"body": "b"}), "Title is required (up to 100 characters)."),
        (json!({"title": "t", "body": ""}), "Message is required (up to 240 characters)."),
        (
            json!({"title": "t", "body": "b", "route": "https://example.com"}),
            "Link must be an app path like /events or /tasks.",
        ),
        (
            json!({"title": "t", "body": "b", "scheduled_at": "2026-01-01T10:00"}),
            "scheduled_at must include a time zone.",
        ),
        (json!({"title": "t", "body": "b", "scheduled_at": "2020-01-01T10:00Z"}), "scheduled_at is in the past."),
        (
            json!({"title": "t", "body": "b", "respect_quiet_hours": "false"}),
            "respect_quiet_hours must be true or false.",
        ),
    ] {
        team.holder("POST", path, &body).await.assert_bad(message);
    }

    let mut muids = audience(&team).await;
    let audience = json!({"type": "muids", "ids": muids});
    let draft = team
        .holder("POST", path, &json!({"title": " Hello ", "body": "World", "route": "/tasks", "audience": audience}))
        .await;
    assert_eq!(draft.general(), Some("Campaign saved."));
    let d = draft.ok().clone();
    let name: Option<String> = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(&team.holder.id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(d["id"].as_str().unwrap().len(), 36);
    assert_eq!(
        (&d["title"], &d["status"], &d["target_count"], &d["scheduled_at"], &d["created_by"]),
        (&json!("Hello"), &json!("draft"), &json!(1), &Value::Null, &json!(name)),
        "the inactive device and the suspended account do not count (W2-NTF-13)"
    );
    muids.dedup();
    assert_eq!(d["audience"], json!({"type": "muids", "ids": muids}), "W2-NTF-13: one active, unsuspended device");

    let at = (Utc::now() + Duration::hours(2)).with_timezone(&chrono::FixedOffset::east_opt(19_800).unwrap());
    let at = at.with_nanosecond(0).unwrap();
    let when = at.format("%Y-%m-%dT%H:%M:%S%:z").to_string();
    let scheduled = team
        .holder(
            "POST",
            path,
            &json!({"title": "Later", "body": "b", "scheduled_at": when,
                                                      "respect_quiet_hours": false}),
        )
        .await;
    let s = scheduled.ok().clone();
    assert_eq!(
        (&s["status"], &s["scheduled_at"], &s["respect_quiet_hours"]),
        (&json!("scheduled"), &json!(when), &json!(false))
    );
    assert_eq!(s["audience"], json!({"type": "all", "ids": []}));
    let stored: NaiveDateTime = sqlx::query_scalar("SELECT scheduled_at FROM push_campaign WHERE id = ?")
        .bind(s["id"].as_str().unwrap())
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(stored, at.naive_utc(), "kept in UTC");
    let (_, remarks, _, new) = team.last_log(s["id"].as_str().unwrap(), "PUSH_CAMPAIGN_CREATE").await.unwrap();
    assert_eq!((&new["title"], &new["scheduled_at"]), (&json!("Later"), &json!(when)));
    assert!(remarks.is_some());

    let list = team.t.get(path, Some(&team.holder_token)).await;
    let ids: Vec<&Value> = list.ok()["campaigns"].as_array().unwrap().iter().map(|c| &c["id"]).take(2).collect();
    assert_eq!(ids, [&s["id"], &d["id"]], "newest first");
    let utc = at.naive_utc().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    assert_eq!(list.ok()["campaigns"][0]["scheduled_at"], json!(utc));

    let act = |id: &str, action: &str| {
        let p = format!("{path}{id}/{action}/");
        let team = &team;
        async move { team.holder("POST", &p, &json!({})).await }
    };
    let missing = act("nope", "cancel").await;
    assert_eq!((missing.status, &missing.json["statusCode"]), (StatusCode::NOT_FOUND, &json!(400)));
    assert_eq!(missing.general(), Some("Campaign not found."));
    let id = d["id"].as_str().unwrap();
    assert_eq!(act(id, "pause").await.general(), Some("Unknown action."));
    assert_eq!(act(id, "send").await.general(), Some("Sending started."), "sending ones cancel too");
    let cancel = act(id, "cancel").await;
    assert_eq!((cancel.ok(), cancel.general()), (&json!({"status": "cancelled"}), Some("Campaign cancelled.")));
    act(id, "cancel").await.assert_bad("This campaign is already cancelled.");
    assert!(team.last_log(id, "PUSH_CAMPAIGN_CANCEL").await.is_some());
    clear(&team).await;
}

/// A role audience counts holders of the role, not users whose link was
/// revoked though still marked verified and active (W2-NTF-36).
#[tokio::test]
async fn a_role_audience_leaves_out_revoked_links() {
    const TITLE: &str = "RS campaign role";
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(14).await else { return };
    let pool = &team.t.pool;
    clear(&team).await;
    add_device(&team, &team.holder.id, &fcm("campaign-role"), true).await;
    crate::common::grant(pool, &team.holder, TITLE, true, true).await;
    let holder = team.holder.id.as_str();
    let revoke = |at: &'static str| {
        let sql = format!(
            "UPDATE user_role_link l JOIN role r ON r.id = l.role_id SET l.revoked_at = {at}
             WHERE l.user_id = ? AND r.title = ?"
        );
        async move { sqlx::query(sqlx::AssertSqlSafe(sql)).bind(holder).bind(TITLE).execute(pool).await.unwrap() }
    };
    let counted = || async {
        let body = json!({"title": "Role", "body": "b", "audience": {"type": "roles", "ids": [TITLE]}});
        let res = team.holder("POST", "push/admin/campaigns/", &body).await;
        res.ok()["target_count"].clone()
    };
    revoke("UTC_TIMESTAMP()").await;
    assert_eq!(counted().await, json!(0), "a revoked link");
    revoke("NULL").await;
    assert_eq!(counted().await, json!(1), "a held link");
    sqlx::query("DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?")
        .bind(&team.holder.id)
        .bind(TITLE)
        .execute(pool)
        .await
        .unwrap();
    clear(&team).await;
}

/// `GET push/admin/campaigns/{id}/` (Django PR #3538): one campaign as the
/// list shows it, beside the actions on `{id}/{action}/`.
#[tokio::test]
async fn one_campaign_is_read_by_id() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(14).await else { return };
    clear(&team).await;
    let path = "push/admin/campaigns/";
    let saved = team.holder("POST", path, &json!({"title": "One", "body": "b"})).await;
    let id = saved.ok()["id"].as_str().unwrap().to_owned();
    let list = team.t.get(path, Some(&team.holder_token)).await;
    let listed = list.ok()["campaigns"].as_array().unwrap().iter().find(|c| c["id"] == json!(id)).unwrap().clone();

    let one = team.t.get(&format!("{path}{id}/"), Some(&team.admin_token)).await;
    assert_eq!(one.ok(), &json!({"campaign": listed}), "the list's item, for the Admin too");
    assert_eq!(one.ok()["campaign"]["created_by"], saved.ok()["created_by"]);
    let missing = team.t.get(&format!("{path}nope/"), Some(&team.holder_token)).await;
    assert_eq!((missing.status, &missing.json["statusCode"]), (StatusCode::NOT_FOUND, &json!(400)));
    assert_eq!(missing.general(), Some("Campaign not found."));
    assert_eq!(team.t.get(&format!("{path}{id}/"), Some(&team.plain_token)).await.status, StatusCode::FORBIDDEN);
    let posted = team.holder("POST", &format!("{path}{id}/"), &json!({})).await;
    assert_eq!(posted.status, StatusCode::METHOD_NOT_ALLOWED);
    let cancelled = team.holder("POST", &format!("{path}{id}/cancel/"), &json!({})).await;
    assert_eq!(cancelled.general(), Some("Campaign cancelled."), "the actions still route");
    let after = team.t.get(&format!("{path}{id}/"), Some(&team.holder_token)).await;
    assert_eq!(after.ok()["campaign"]["status"], json!("cancelled"));
    clear(&team).await;
}
