//! Access, the announcement list, create, edit and delete.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::Team;
use crate::notify_feed::hex_id;

const ROUTES: [(&str, &str); 7] = [
    ("GET", "notification/activity-log/"),
    ("POST", "notification/admin/broadcast/"),
    ("GET", "notification/broadcast/list/all/"),
    ("POST", "notification/broadcast/create/"),
    ("PATCH", "notification/broadcast/update/id/x/"),
    ("DELETE", "notification/broadcast/delete/id/x/"),
    ("DELETE", "notification/broadcast/delete/all/"),
];

#[tokio::test]
async fn only_the_team_reaches_the_tools() {
    let Some(team) = Team::start(0).await else { return };
    for (method, path) in ROUTES {
        let res = team.t.json(method, path, Some(&team.plain_token), &json!({})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{method} {path}: {}", res.json);
        assert_eq!(res.general(), Some("You do not have permission to access this resource."));
    }
    team.admin("GET", "notification/broadcast/list/all/", &json!({})).await.ok();
    team.holder("GET", "notification/broadcast/list/all/", &json!({})).await.ok();
}

/// A broadcast row the team tools must not change: an event announcement.
async fn system_row(team: &Team) -> String {
    let id = hex_id();
    sqlx::query(
        "INSERT INTO broadcast_notification (id, title, description, target_type, target_id, created_by, created_at,
             expires_at, notif_type, category)
         VALUES (?, 'NTT system', 'not ours', 'event_interest', 'no-such-event', ?, UTC_TIMESTAMP(),
             UTC_TIMESTAMP() + INTERVAL 1 DAY, 'EVENT_CREATED', 'NTT')",
    )
    .bind(&id)
    .bind(&team.admin.id)
    .execute(&team.t.pool)
    .await
    .unwrap();
    id
}

async fn drop_system_rows(team: &Team) {
    sqlx::query("DELETE FROM broadcast_notification WHERE category = 'NTT'").execute(&team.t.pool).await.unwrap();
}

#[tokio::test]
async fn create_edit_and_delete_an_announcement() {
    let Some(team) = Team::start(2).await else { return };
    let bad = team
        .admin(
            "POST",
            "notification/broadcast/create/",
            &json!({"title": " ", "description": "d", "url": "http://example.com/x", "expires_at": "soon"}),
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        bad.json["message"]["general"][0],
        json!({
            "title": ["This field may not be blank."],
            "url": ["Enter an https:// link or an app path starting with /."],
            "expires_at": ["Datetime has wrong format. Use one of these formats instead: YYYY-MM-DDThh:mm[:ss[.uuuuuu]][+HH:MM|-HH:MM|Z]."],
        })
    );

    let body =
        json!({"title": " Hello ", "description": "World", "url": "/events", "expires_at": "2030-01-02T10:00+05:30"});
    let res = team.admin("POST", "notification/broadcast/create/", &body).await;
    assert_eq!(res.general(), Some("Broadcast notification created successfully."));
    let row = res.ok().clone();
    let id = row["id"].as_str().unwrap().to_owned();
    assert_eq!(row["title"], "Hello");
    assert_eq!(row["expires_at"], "2030-01-02T04:30:00Z");
    assert_eq!(row["target_details"], json!({"type": "global", "name": "Global (All Users)"}));
    assert_eq!((row["source"].clone(), row["created_by"].clone()), (json!("team"), json!(team.admin.id)));
    let stored: (String, Option<String>, String) =
        sqlx::query_as("SELECT id, notif_type, category FROM broadcast_notification WHERE id = ?")
            .bind(id.replace('-', ""))
            .fetch_one(&team.t.pool)
            .await
            .unwrap();
    assert_eq!(stored, (id.replace('-', ""), None, "SYSTEM".to_owned()), "stored in Django's 32-digit form");
    let (action, remarks, _, new) = team.last_log(&id, "NOTIF_BROADCAST_CREATE").await.unwrap();
    assert_eq!(action, "NOTIF_BROADCAST_CREATE");
    let remarks = remarks.unwrap();
    assert!(remarks.starts_with("Admins") && remarks.ends_with(" · Global (All Users)"), "{remarks}");
    assert_eq!(new["url"], "/events");
    assert_eq!(new["expires_at"], "2030-01-02T04:30:00+00:00");
    assert_eq!(new["_audit"]["roles"][0], "Admins");

    let listed = team.admin("GET", "notification/broadcast/list/all/", &json!({})).await;
    assert!(listed.ok().as_array().unwrap().iter().any(|r| r["id"] == json!(id)), "unpaged: a bare list");
    let paged = team.admin("GET", "notification/broadcast/list/all/?page_size=1", &json!({})).await;
    let paged = paged.ok();
    assert_eq!((paged["page"].clone(), paged["page_size"].clone()), (json!(1), json!(1)));
    assert_eq!(paged["results"].as_array().unwrap().len(), 1);

    let path = format!("notification/broadcast/update/id/{}/", id.replace('-', ""));
    let res = team.holder("PATCH", &path, &json!({"title": "Hi", "description": "World"})).await;
    assert_eq!(res.ok()["title"], "Hi");
    let (action, remarks, old, new) = team.last_log(&id, "NOTIF_BROADCAST_UPDATE").await.unwrap();
    assert_eq!(action, "NOTIF_BROADCAST_UPDATE");
    assert_eq!(remarks.as_deref(), Some("Global (All Users)"), "the holder has no team role");
    assert_eq!((old, new["title"].clone()), (json!({"title": "Hello"}), json!("Hi")), "only what changed");
    let logged = team.log_count(&id).await;
    team.admin("PATCH", &path, &json!({"title": "Hi"})).await.ok();
    assert_eq!(team.log_count(&id).await, logged, "a save that changes nothing is not logged");
    team.admin("PATCH", &path, &json!({"url": "javascript:alert(1)"})).await.json["message"]["general"][0]["url"]
        .as_array()
        .expect("the link rule holds on edit too");
    team.admin("PATCH", "notification/broadcast/update/id/not-a-uuid/", &json!({}))
        .await
        .assert_bad("Broadcast notification not found");
    team.admin("PATCH", &format!("notification/broadcast/update/id/{}/", hex_id()), &json!({}))
        .await
        .assert_bad("Broadcast notification not found");
    let system = system_row(&team).await;
    let res = team.admin("PATCH", &format!("notification/broadcast/update/id/{system}/"), &json!({"title": "x"})).await;
    res.assert_bad("Only team announcements can be edited or deleted");
    let res = team.admin("DELETE", &format!("notification/broadcast/delete/id/{system}/"), &json!({})).await;
    res.assert_bad("Only team announcements can be edited or deleted");

    sqlx::query("INSERT INTO broadcast_notification_read (id, broadcast_id, user_id, read_at) VALUES (?, ?, ?, UTC_TIMESTAMP())")
        .bind(hex_id())
        .bind(id.replace('-', ""))
        .bind(&team.holder.id)
        .execute(&team.t.pool)
        .await
        .unwrap();
    let res = team.admin("DELETE", &format!("notification/broadcast/delete/id/{id}/"), &json!({})).await;
    res.ok();
    assert_eq!(res.general(), Some("Broadcast notification deleted successfully"));
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM broadcast_notification WHERE id = ?)
              + (SELECT COUNT(*) FROM broadcast_notification_read WHERE broadcast_id = ?)",
    )
    .bind(id.replace('-', ""))
    .bind(id.replace('-', ""))
    .fetch_one(&team.t.pool)
    .await
    .unwrap();
    assert_eq!(left, 0, "the row and its receipts are gone");
    let (action, _, old, _) = team.last_log(&id, "NOTIF_BROADCAST_DELETE").await.unwrap();
    assert_eq!((action.as_str(), old["title"].clone()), ("NOTIF_BROADCAST_DELETE", json!("Hi")));
    team.admin("DELETE", &format!("notification/broadcast/delete/id/{id}/"), &json!({}))
        .await
        .assert_bad("Broadcast notification not found");
    drop_system_rows(&team).await;
}

#[tokio::test]
async fn delete_all_removes_team_rows_only() {
    let Some(team) = Team::start(4).await else { return };
    let empty = team.admin("DELETE", "notification/broadcast/delete/all/", &json!({})).await;
    empty.assert_bad("No broadcast notifications to delete");
    let mut ids = Vec::new();
    for title in ["one", "two"] {
        let body = json!({"title": title, "description": "d", "expires_at": "2030-01-01"});
        let res = team.admin("POST", "notification/broadcast/create/", &body).await;
        ids.push(res.ok()["id"].as_str().unwrap().to_owned());
    }
    let system = system_row(&team).await;
    let res = team.holder("DELETE", "notification/broadcast/delete/all/", &json!({})).await;
    res.ok();
    assert_eq!(res.general(), Some("All 2 broadcast notification(s) deleted successfully"));
    let (action, _, old, _) = team.last_log("all", "NOTIF_BROADCAST_DEL_ALL").await.unwrap();
    assert_eq!(action, "NOTIF_BROADCAST_DEL_ALL");
    assert_eq!((old["count"].clone(), old["truncated"].clone()), (json!(2), json!(false)));
    let listed: Vec<Value> = old["items"].as_array().unwrap().clone();
    assert_eq!(listed.len(), 2);
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM broadcast_notification WHERE id = ?")
        .bind(&system)
        .fetch_one(&team.t.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1, "an event announcement survives (W2-NTF-25)");
    for id in ids {
        let gone: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM broadcast_notification WHERE id = ?")
            .bind(id.replace('-', ""))
            .fetch_one(&team.t.pool)
            .await
            .unwrap();
        assert_eq!(gone, 0);
    }
    drop_system_rows(&team).await;
}
