//! Who announces a new record, and to whom (W4-MED-2).
//!
//! The campus shows go to everyone as one global broadcast: those tests
//! hold the feed tests' `GLOBAL` lock for writing. Office Hours go to the
//! learners of their tagged groups.

use serde_json::{Value, json};

use super::{Crew, broadcasts, mark, notified};
use crate::common::wait_for_body;
use crate::notify_feed::GLOBAL;
use crate::notify_push::PUSH;

/// The note of a create that was not announced.
const NOTE: &str = " It was not announced to all users: that needs the Push Notifications permission.";

/// The capability that announces everywhere.
const PUSH_NOTIFICATIONS: &str = "Push Notifications";

/// Gives the `i`-th account the Push Notifications capability (a row
/// another account made, so the team tests' cleanup leaves it alone).
async fn capability(c: &Crew, i: usize, by: usize) {
    sqlx::query(
        "INSERT INTO dynamic_user (id, type, user_id, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(PUSH_NOTIFICATIONS)
    .bind(c.id(i))
    .bind(c.id(by))
    .bind(c.id(by))
    .execute(c.pool())
    .await
    .unwrap();
    let p = crate::common::Pending::new(&[]).await.unwrap();
    p.core().await.django_cache.delete(&["dynamic_access:version"]).await;
}

/// Removes the capability rows of `c`'s accounts.
async fn drop_capability(c: &Crew, i: usize) {
    sqlx::query("DELETE FROM dynamic_user WHERE type = ? AND user_id = ?")
        .bind(PUSH_NOTIFICATIONS)
        .bind(c.id(i))
        .execute(c.pool())
        .await
        .unwrap();
}

/// Creates a record; its id and the answer's message.
async fn create(c: &Crew, who: usize, slug: &str, body: &Value) -> (String, String) {
    let res = c.json("POST", &format!("{slug}/"), Some(who), body).await;
    (res.ok()["id"].as_str().unwrap().to_owned(), res.general().unwrap().to_owned())
}

#[tokio::test]
async fn campus_shows_reach_everyone_only_from_the_push_permission() {
    let _all = GLOBAL.write().await;
    // An Admin, an Associate, and an Associate with Push Notifications.
    let Some(c) = Crew::start(&[], &[&["Admins"], &["Associate"], &["Associate"]]).await else { return };
    capability(&c, 2, 0).await;
    let m = mark();
    let episode = json!({"topic": m, "campus": "CET", "date": "2031-06-27", "time": "10:00"});

    let (id, text) = create(&c, 0, "salt-mango-tree", &episode).await;
    assert_eq!(text, "Salt Mango Tree episode created successfully.");
    assert_eq!(broadcasts(c.pool(), &id).await, [format!("SALT_MANGO_TREE_ANNOUNCED:{id}:1")]);
    let ctx: String =
        sqlx::query_scalar("SELECT CAST(context AS CHAR) FROM broadcast_notification WHERE entity_id = ?")
            .bind(&id)
            .fetch_one(c.pool())
            .await
            .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&ctx).unwrap(), json!({"title": m, "campus": "CET"}));
    let res = c.json("PATCH", &format!("salt-mango-tree/{id}/"), Some(0), &json!({"topic": "again"})).await;
    res.ok();
    assert_eq!(broadcasts(c.pool(), &id).await.len(), 1, "an edit announces nothing");

    let (id, text) = create(&c, 1, "inspiration-station", &episode).await;
    assert_eq!(text, format!("Inspiration Station episode created successfully.{NOTE}"));
    assert_eq!(broadcasts(c.pool(), &id).await, Vec::<String>::new());

    let gys = json!({"title": m, "campus": "CET", "date": "2031-06-27", "time": "10:00"});
    let (id, text) = create(&c, 2, "grab-your-superpowers", &gys).await;
    assert_eq!(text, "Grab Your Superpowers session created successfully.");
    assert_eq!(broadcasts(c.pool(), &id).await, [format!("GRAB_YOUR_SUPERPOWERS_ANNOUNCED:{id}:1")]);
    drop_capability(&c, 2).await;
    c.finish().await;
}

#[tokio::test]
async fn office_hours_reach_their_learners_once_from_a_lead_of_every_group() {
    // 0 leads A and B, 1 leads A only, 2 is an Associate; 3 learns in A
    // and B, 4 in B only, 5 nowhere.
    let roles: [&[&str]; 6] = [&["IG Lead"], &["IG Lead"], &["Associate"], &[], &[], &[]];
    let Some(c) = Crew::start(&[], &roles).await else { return };
    let m = mark();
    let (a, code_a) = c.ig(0, &format!("{m} A")).await;
    let (b, code_b) = c.ig(0, &format!("{m} B")).await;
    for (who, code) in [(0, &code_a), (0, &code_b), (1, &code_a)] {
        crate::common::grant(c.pool(), &c.users[who], &format!("{code} IGLead"), true, true).await;
    }
    for (who, ig) in [(3, &a), (3, &b), (4, &b)] {
        c.learner(who, ig).await;
    }
    // Roles are read at the first request, so these grants count.
    let body = |igs: Vec<&str>| json!({"title": m, "performer": null, "date": "27/06/2031", "time": "10:00", "interest_groups": igs});

    let (id, text) = create(&c, 0, "office-hours", &body(vec![&a, &b])).await;
    assert_eq!(text, "Office Hours session created successfully.");
    let mut want = vec![c.id(3).to_owned(), c.id(4).to_owned()];
    want.sort();
    assert_eq!(notified(c.pool(), &id).await, want, "each learner once, nobody else");
    let row: (String, String, String) = sqlx::query_as(
        "SELECT type, CAST(context AS CHAR), dedupe_key FROM notification WHERE entity_id = ? AND user_id = ?",
    )
    .bind(&id)
    .bind(c.id(3))
    .fetch_one(c.pool())
    .await
    .unwrap();
    assert_eq!((row.0.as_str(), row.2), ("OFFICE_HOURS_ANNOUNCED", format!("OFFICE_HOURS_ANNOUNCED:{id}:1")));
    assert_eq!(serde_json::from_str::<Value>(&row.1).unwrap(), json!({"title": m, "performer": "TBA"}));

    let (id, text) = create(&c, 1, "office-hours", &body(vec![&a, &b])).await;
    assert_eq!(text, format!("Office Hours session created successfully.{NOTE}"), "a lead of some groups only");
    assert_eq!(notified(c.pool(), &id).await, Vec::<String>::new());
    let (id, text) = create(&c, 1, "office-hours", &body(vec![&a])).await;
    assert_eq!(text, "Office Hours session created successfully.");
    assert_eq!(notified(c.pool(), &id).await, [c.id(3)]);
    let (id, text) = create(&c, 2, "office-hours", &body(vec![&b])).await;
    assert_eq!(text, format!("Office Hours session created successfully.{NOTE}"));
    assert_eq!(notified(c.pool(), &id).await, Vec::<String>::new());
    c.finish().await;
}

#[tokio::test]
async fn office_hours_announcements_are_pushed_when_switched_on() {
    let _push = PUSH.lock().await;
    let Some(c) = Crew::start(&[("FIREBASE_CREDENTIALS", "/no-such-file.json")], &[&["Admins"], &[]]).await else {
        return;
    };
    let m = mark();
    let (a, _) = c.ig(0, &format!("{m} A")).await;
    c.learner(1, &a).await;
    sqlx::query("DELETE FROM push_config").execute(c.pool()).await.unwrap();
    sqlx::query(
        "INSERT INTO push_config (`key`, value, updated_by, updated_at)
         VALUES ('types', '{\"OFFICE_HOURS_ANNOUNCED\": true}', ?, UTC_TIMESTAMP())",
    )
    .bind(c.id(0))
    .execute(c.pool())
    .await
    .unwrap();
    let body = json!({"title": m, "performer": "Ann", "date": "27/06/2031", "time": "10:00", "interest_groups": [a]});
    let (id, _) = create(&c, 0, "office-hours", &body).await;
    let key = format!("OFFICE_HOURS_ANNOUNCED:{id}:1");
    let task = wait_for_body("mu_celery.push_tasks.send_activity_push", |b| b[0][6] == key.as_str()).await;
    assert_eq!(task[0][0], "OFFICE_HOURS_ANNOUNCED");
    assert_eq!(task[0][2], json!([c.id(1)]));
    assert_eq!(task[0][7]["entity_id"], id.as_str());
    sqlx::query("DELETE FROM push_config").execute(c.pool()).await.unwrap();
    c.finish().await;
}
