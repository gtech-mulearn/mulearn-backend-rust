//! Co-owners (`manage/{id}/co-owners/…`): a manager adds and removes them;
//! a co-owner then manages the event; each change is logged, audited and
//! told to the user.

use serde_json::{Value, json};

use super::{E, Suite, audited, cleanup, event, logged, notices};

const MARK: &str = "rs-w4-owners-";

#[tokio::test]
async fn co_owners_are_added_and_removed_by_managers() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let (owner, otok) = s.user(10).await;
    let (helper, htok) = s.user(11).await;
    let (other, xtok) = s.user(12).await;
    let ev = event(pool, MARK, "Talk", &owner, &[]).await;
    let title = format!("{MARK}Talk");
    let base = format!("{E}/manage/{ev}/co-owners/");

    let empty = s.t.get(&base, Some(&otok)).await;
    assert_eq!((empty.ok(), empty.general()), (&json!([]), Some("Co-owners retrieved.")));
    s.t.get(&base, Some(&xtok)).await.assert_bad("Permission denied.");
    let anon = s.t.get(&base, None).await;
    assert_eq!((anon.status.as_u16(), anon.json["statusCode"].clone()), (403, json!(1000)), "login first");
    let add = |tok: String, body: Value| {
        let (app, base) = (&s.t, base.clone());
        async move { app.json("POST", &base, Some(&tok), &body).await }
    };
    add(xtok.clone(), json!({"user_id": helper.id})).await.assert_bad("Permission denied.");
    add(otok.clone(), json!({})).await.assert_bad("user_id is required.");
    add(otok.clone(), json!({"user_id": ""})).await.assert_bad("user_id is required.");
    add(otok.clone(), json!({"user_id": uuid::Uuid::new_v4().to_string()})).await.assert_bad("User not found.");
    add(otok.clone(), json!({"user_id": owner.id})).await.assert_bad("The event creator is already the owner.");
    assert_eq!(logged(pool, &ev).await, Vec::<Value>::new());

    // The helper cannot manage the event yet.
    s.t.get(&format!("{E}/manage/{ev}/"), Some(&htok))
        .await
        .assert_bad("You do not have permission to manage this event.");
    let res = add(otok.clone(), json!({"user_id": helper.id})).await;
    assert_eq!(res.general(), Some("Co-owner added."));
    let added = res.ok().clone();
    let cid = added["id"].as_str().unwrap().to_owned();
    assert_eq!(added["entity_id"], json!(helper.id));
    assert_eq!((&added["user"]["id"], &added["user"]["muid"]), (&json!(helper.id), &json!(helper.muid)));
    assert_eq!((&added["added_by"]["id"], &added["added_by"]["muid"]), (&json!(owner.id), &json!(owner.muid)));
    assert!(added["added_at"].is_string());
    add(otok.clone(), json!({"user_id": helper.id})).await.assert_bad("User is already a co-owner.");
    let name: String =
        sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?").bind(&helper.id).fetch_one(pool).await.unwrap();
    assert_eq!(
        logged(pool, &ev).await,
        [json!({"action": "CO_OWNER_ADDED", "details": {"name": name, "muid": helper.muid, "user_id": helper.id}})]
    );
    assert_eq!(audited(pool, &cid).await, ["EVENT_UPDATE"]);
    let text = format!("You have been added as a co-owner of \"{title}\".");
    assert_eq!(
        notices(pool, &ev).await,
        [(helper.id.clone(), "EVENT_CO_OWNER_ADDED".to_owned(), "Added as Co-Owner".to_owned(), text.clone())]
    );

    // A co-owner manages the event, its co-owners included.
    s.t.get(&format!("{E}/manage/{ev}/"), Some(&htok)).await.ok();
    let listed = s.t.get(&base, Some(&htok)).await;
    assert_eq!(listed.ok().as_array().unwrap().len(), 1);
    assert_eq!(listed.ok()[0]["id"], json!(cid));
    assert_eq!(listed.ok()[0]["user"], added["user"]);

    let remove = format!("{base}{cid}/");
    s.t.json("DELETE", &remove, Some(&xtok), &json!({})).await.assert_bad("Permission denied.");
    s.t.json("DELETE", &format!("{base}{}/", uuid::Uuid::new_v4()), Some(&otok), &json!({}))
        .await
        .assert_bad("Co-owner record not found.");
    let gone = s.t.json("DELETE", &remove, Some(&otok), &json!({})).await;
    assert_eq!((gone.ok(), gone.general()), (&json!({}), Some("Co-owner removed.")));
    s.t.json("DELETE", &remove, Some(&otok), &json!({})).await.assert_bad("Co-owner record not found.");
    assert_eq!(s.t.get(&base, Some(&otok)).await.ok(), &json!([]));
    s.t.get(&base, Some(&htok)).await.assert_bad("Permission denied.");
    let log = logged(pool, &ev).await;
    assert_eq!(
        log,
        [
            json!({"action": "CO_OWNER_ADDED", "details": {"name": name, "muid": helper.muid, "user_id": helper.id}}),
            json!({"action": "CO_OWNER_REMOVED", "details": {"name": name, "muid": helper.muid, "user_id": helper.id}}),
        ]
    );
    assert_eq!(audited(pool, &cid).await, ["EVENT_UPDATE", "EVENT_UPDATE"]);
    let removed = format!("You have been removed as a co-owner of \"{title}\".");
    let mut want = vec![
        (helper.id.clone(), "EVENT_CO_OWNER_ADDED".to_owned(), "Added as Co-Owner".to_owned(), text),
        (helper.id.clone(), "EVENT_CO_OWNER_REMOVED".to_owned(), "Removed as Co-Owner".to_owned(), removed),
    ];
    want.sort();
    assert_eq!(notices(pool, &ev).await, want);

    // A deleted event has no co-owners to manage.
    sqlx::query("UPDATE events SET deleted_at = UTC_TIMESTAMP() WHERE id = ?").bind(&ev).execute(pool).await.unwrap();
    s.t.get(&base, Some(&otok)).await.assert_bad("Event not found.");

    cleanup(pool, MARK).await;
    s.take_all(&[&owner, &helper, &other]).await;
}
