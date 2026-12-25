//! `POST push/admin/campaigns/{id}/send/`: a draft or scheduled campaign
//! is marked `sending` and its first chunk queued for Django's workers.

use axum::http::StatusCode;
use chrono::NaiveDateTime;
use serde_json::json;

use super::PUSH;
use crate::common::{bodies, queued};
use crate::notify_team::Team;

const CHUNK: &str = "mu_celery.push_tasks.send_campaign_chunk";

/// A draft campaign of the holder's, by id.
async fn draft(team: &Team, title: &str) -> String {
    let res = team.holder("POST", "push/admin/campaigns/", &json!({"title": title, "body": "b"})).await;
    res.ok()["id"].as_str().unwrap().to_owned()
}

/// A campaign of the holder's scheduled for 2099, by id.
async fn scheduled(team: &Team, title: &str) -> String {
    let body = json!({"title": title, "body": "b", "scheduled_at": "2099-01-01T10:00Z"});
    let res = team.holder("POST", "push/admin/campaigns/", &body).await;
    assert_eq!(res.ok()["status"], "scheduled");
    res.ok()["id"].as_str().unwrap().to_owned()
}

async fn status(team: &Team, id: &str) -> (String, NaiveDateTime) {
    sqlx::query_as("SELECT status, updated_at FROM push_campaign WHERE id = ?")
        .bind(id)
        .fetch_one(&team.t.pool)
        .await
        .unwrap()
}

async fn forget(team: &Team) {
    for sql in [
        "DELETE FROM system_action_log WHERE entity_id IN (SELECT id FROM push_campaign WHERE created_by = ?)",
        "DELETE FROM push_campaign WHERE created_by = ?",
    ] {
        sqlx::query(sql).bind(&team.holder.id).execute(&team.t.pool).await.unwrap();
    }
}

#[tokio::test]
async fn send_marks_the_campaign_and_queues_its_first_chunk() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start(16).await else { return };
    forget(&team).await;
    let id = draft(&team, "RS send").await;
    let path = format!("push/admin/campaigns/{id}/send/");
    assert_eq!(team.t.json("POST", &path, Some(&team.plain_token), &json!({})).await.status, StatusCode::FORBIDDEN);
    assert_eq!(team.t.json("POST", &path, None, &json!({})).await.status, StatusCode::FORBIDDEN);
    let missing = team.holder("POST", "push/admin/campaigns/nope/send/", &json!({})).await;
    assert_eq!((missing.status, missing.general()), (StatusCode::NOT_FOUND, Some("Campaign not found.")));
    let (_, before) = status(&team, &id).await;
    let res = team.holder("POST", &path, &json!({})).await;
    assert_eq!((res.ok(), res.general()), (&json!({"status": "sending"}), Some("Sending started.")));
    let (now, after) = status(&team, &id).await;
    assert_eq!(now, "sending");
    assert!(after > before, "updated_at is stamped");
    assert!(queued(CHUNK).await.contains(&json!([id, null])), "the first chunk is queued");
    let (_, remarks, _, _) = team.last_log(&id, "PUSH_CAMPAIGN_SEND").await.expect("logged");
    assert!(remarks.is_some());
    team.holder("POST", &path, &json!({})).await.assert_bad("This campaign is already sending.");
    assert_eq!(bodies(CHUNK).await.iter().filter(|b| b[0] == json!([id, null])).count(), 1, "queued once");
    let cancel = team.holder("POST", &format!("push/admin/campaigns/{id}/cancel/"), &json!({})).await;
    assert_eq!(cancel.general(), Some("Campaign cancelled."));
    team.holder("POST", &path, &json!({})).await.assert_bad("This campaign is already cancelled.");
    assert_eq!(team.t.get(&path, Some(&team.holder_token)).await.status, StatusCode::METHOD_NOT_ALLOWED);
    let later = scheduled(&team, "RS send later").await;
    team.admin("POST", &format!("push/admin/campaigns/{later}/send/"), &json!({})).await.ok();
    assert_eq!(status(&team, &later).await.0, "sending", "a scheduled one starts now");
    assert!(queued(CHUNK).await.contains(&json!([later, null])));
    forget(&team).await;
}

#[tokio::test]
async fn an_unconfigured_server_or_a_lost_queue_leaves_the_campaign_as_it_was() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start_with(16, &[("FIREBASE_CREDENTIALS", "")]).await else { return };
    forget(&team).await;
    let id = draft(&team, "RS send off").await;
    let path = format!("push/admin/campaigns/{id}/send/");
    team.holder("POST", &path, &json!({}))
        .await
        .assert_bad("Push is not configured on this server (FIREBASE_CREDENTIALS).");
    assert_eq!(status(&team, &id).await.0, "draft");
    assert!(team.last_log(&id, "PUSH_CAMPAIGN_SEND").await.is_none());
    forget(&team).await;
    drop(team);

    // The queue is down: the campaign goes back to draft (W2-NTF-39).
    let Some(team) = Team::start_with(16, &[("MULEARN_RS_CELERY_BROKER", "redis://127.0.0.1:1/4")]).await else {
        return;
    };
    for (id, was) in
        [(draft(&team, "RS send lost").await, "draft"), (scheduled(&team, "RS send lost later").await, "scheduled")]
    {
        let res = team.holder("POST", &format!("push/admin/campaigns/{id}/send/"), &json!({})).await;
        assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(status(&team, &id).await.0, was, "it can be sent again");
    }
    forget(&team).await;
}
