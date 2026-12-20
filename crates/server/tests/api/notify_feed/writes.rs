//! The feed's writes and the unread badge.

use axum::http::StatusCode;
use redis::AsyncCommands as _;
use serde_json::{Value, json};

use super::{Feed, Own, hex_id, own_state, receipts, shown};

/// The tests' offsets into [`super::LONER`] (after the list tests').
const READ_ONE: u32 = 3;
const ARCHIVE: u32 = 4;
const BULK: u32 = 5;
const ALL: u32 = 6;
const BADGE: u32 = 7;
const STRANGER: u32 = 8;

#[track_caller]
fn assert_missing(res: &crate::common::Res) {
    assert_eq!(res.status, StatusCode::NOT_FOUND, "{}", res.json);
    assert_eq!((res.json["statusCode"].clone(), res.general()), (json!(404), Some("Notification not found")));
}

#[tokio::test]
async fn read_one_marks_own_rows_and_broadcasts() {
    let Some(f) = Feed::start(READ_ONE, "T-READ1").await else { return };
    let own = f.insert(&f.own(10)).await;
    let res = f.call("PATCH", &format!("notification/{own}/read/"), &json!({})).await;
    res.ok();
    assert_eq!(res.general(), Some("Notification marked as read"));
    assert_eq!(own_state(&f.t.pool, &own).await, (true, true, false));
    let at: Option<chrono::NaiveDateTime> = sqlx::query_scalar("SELECT read_at FROM notification WHERE id = ?")
        .bind(&own)
        .fetch_one(&f.t.pool)
        .await
        .unwrap();
    f.call("PATCH", &format!("notification/{}/read/", shown(&own)), &json!({})).await.ok();
    let again: Option<chrono::NaiveDateTime> = sqlx::query_scalar("SELECT read_at FROM notification WHERE id = ?")
        .bind(&own)
        .fetch_one(&f.t.pool)
        .await
        .unwrap();
    assert_eq!(at, again, "a second read keeps the first time; the hyphenated id works too");

    let shared = f.mine(20).await;
    f.call("PATCH", &format!("notification/%7B{}%7D/read/", shown(&shared).to_uppercase()), &json!({})).await.ok();
    f.call("PATCH", &format!("notification/urn:uuid:{shared}/read/"), &json!({})).await.ok();
    let rows = receipts(&f.t.pool, &f.user.id, &shared).await;
    assert_eq!(rows.len(), 1, "one receipt, however often it is read");
    assert!(rows[0].0.is_some() && rows[0].1.is_none());

    let legacy = shown(&hex_id());
    f.insert(&Own { id: legacy.clone(), ..f.own(30) }).await;
    f.call("PATCH", &format!("notification/{}/read/", legacy.replace('-', "")), &json!({})).await.ok();
    assert!(own_state(&f.t.pool, &legacy).await.0, "a pre-2023 hyphenated id is found (W2-NTF-21)");

    let other = crate::common::pick(&f.t.pool, super::LONER, STRANGER).await;
    let theirs = f.insert_for(&other.id, &f.own(40)).await;
    assert_missing(&f.call("PATCH", &format!("notification/{theirs}/read/"), &json!({})).await);
    assert!(!own_state(&f.t.pool, &theirs).await.0);
    let expired = f.broadcast(("event_coowners", &f.event.clone()), 50, true).await;
    assert_missing(&f.call("PATCH", &format!("notification/{expired}/read/"), &json!({})).await);
    let elsewhere = f.broadcast(("event_coowners", "ntf-nobody"), 60, false).await;
    assert_missing(&f.call("PATCH", &format!("notification/{elsewhere}/read/"), &json!({})).await);
    assert_missing(&f.call("PATCH", "notification/not-a-uuid/read/", &json!({})).await);
    sqlx::query("DELETE FROM notification WHERE id = ?").bind(&theirs).execute(&f.t.pool).await.unwrap();
}

#[tokio::test]
async fn archive_and_delete_hide_a_row_for_good() {
    let Some(f) = Feed::start(ARCHIVE, "T-ARCHIVE").await else { return };
    let own = f.insert(&f.own(10)).await;
    let gone = f.insert(&f.own(20)).await;
    let shared = f.mine(30).await;
    let dropped = f.mine(40).await;
    let res = f.call("PATCH", &format!("notification/{own}/archive/"), &json!({})).await;
    assert_eq!(res.general(), Some("Notification archived"));
    for _ in 0..2 {
        let res = f.call("DELETE", &format!("notification/{gone}/"), &json!(null)).await;
        assert_eq!((res.status, res.general()), (StatusCode::OK, Some("Notification deleted")));
        f.call("DELETE", &format!("notification/{dropped}/"), &json!(null)).await.ok();
    }
    f.call("PATCH", &format!("notification/{shared}/archive/"), &json!({})).await.ok();
    assert_eq!(own_state(&f.t.pool, &own).await, (false, false, true));
    assert_eq!(own_state(&f.t.pool, &gone).await, (false, false, true), "delete only archives");
    let rows = receipts(&f.t.pool, &f.user.id, &dropped).await;
    assert_eq!((rows.len(), rows[0].0.is_none(), rows[0].1.is_some()), (1, true, true));
    assert_eq!(f.feed("").await.ok()["count"], 0);
    f.call("PATCH", &format!("notification/{dropped}/read/"), &json!({})).await.ok();
    let rows = receipts(&f.t.pool, &f.user.id, &dropped).await;
    assert!(rows[0].0.is_some() && rows[0].1.is_some(), "an archived broadcast can still be marked read");
    assert_missing(&f.call("DELETE", &format!("notification/{}/", hex_id()), &json!(null)).await);
    let res = f.t.get(&format!("notification/{own}/"), Some(&f.token)).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn bulk_read_counts_what_it_changed() {
    let Some(f) = Feed::start(BULK, "T-BULK").await else { return };
    let unread = f.insert(&f.own(10)).await;
    let read = f.insert(&Own { read: true, ..f.own(20) }).await;
    let shared = f.mine(30).await;
    let elsewhere = f.broadcast(("event_coowners", "ntf-nobody"), 40, false).await;
    let ids = json!({"ids": [shown(&unread), read, shared, shared, elsewhere, "nope", 5, null, 1.5, [1]]});
    let res = f.call("PATCH", "notification/read/", &ids).await;
    res.ok();
    assert_eq!(res.general(), Some("2 notification(s) marked as read"), "bad ids are skipped (W2-NTF-1)");
    assert!(own_state(&f.t.pool, &unread).await.0);
    assert_eq!(receipts(&f.t.pool, &f.user.id, &shared).await.len(), 1);
    assert_eq!(receipts(&f.t.pool, &f.user.id, &elsewhere).await, [], "no receipt for a broadcast the user cannot see");
    let res = f.call("PATCH", "notification/read/", &ids).await;
    assert_eq!(res.general(), Some("0 notification(s) marked as read"));

    let refusals: [Value; 5] = [json!({}), json!({"ids": []}), json!({"ids": "a"}), json!({"ids": null}), json!([1])];
    for body in refusals {
        f.call("PATCH", "notification/read/", &body).await.assert_bad("'ids' must be a non-empty list");
    }
    let many: Vec<String> = (0..101).map(|_| hex_id()).collect();
    f.call("PATCH", "notification/read/", &json!({ "ids": many }))
        .await
        .assert_bad("'ids' must have at most 100 items");
    let res = f.t.form("PATCH", "notification/read/", Some(&f.token), &format!("ids={unread}")).await;
    res.assert_bad("'ids' must be a non-empty list");
}

#[tokio::test]
async fn read_all_and_delete_all_cover_both_sources() {
    let Some(f) = Feed::start(ALL, "T-ALL").await else { return };
    f.insert(&f.own(10)).await;
    f.insert(&Own { expires: Some(f.base), ..f.own(20) }).await;
    f.insert(&Own { read: true, ..f.own(30) }).await;
    let seen = f.mine(40).await;
    f.receipt(&seen, "archived_at").await;
    f.mine(50).await;
    f.broadcast(("event_coowners", &f.event.clone()), 60, true).await;
    let res = f.call("PATCH", "notification/read-all/", &json!(null)).await;
    assert_eq!(res.general(), Some("4 notification(s) marked as read"), "expired own rows too, as Django does");
    let res = f.call("PATCH", "notification/read-all/", &json!(null)).await;
    assert_eq!(res.general(), Some("0 notification(s) marked as read"));
    let res = f.call("DELETE", "notification/delete/all/", &json!(null)).await;
    assert_eq!(res.general(), Some("4 notification(s) deleted"));
    assert_eq!(f.feed("").await.ok()["count"], 0);
    let res = f.call("DELETE", "notification/delete/all/", &json!(null)).await;
    assert_eq!(res.general(), Some("0 notification(s) deleted"));
    let res = f.call("DELETE", "notification/", &json!(null)).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn the_badge_counts_what_the_feed_shows_unread() {
    let Some(f) = Feed::start(BADGE, "T-BADGE").await else { return };
    let first = f.insert(&f.own(10)).await;
    f.insert(&f.own(15)).await;
    f.insert(&Own { expires: Some(f.base), ..f.own(20) }).await;
    f.insert(&Own { archived: true, ..f.own(30) }).await;
    f.insert(&Own { read: true, ..f.own(35) }).await;
    let shared = f.mine(40).await;
    f.receipt(&f.mine(50).await, "read_at").await;
    f.receipt(&f.mine(60).await, "archived_at").await;
    let badge = || async { f.t.get("notification/unread-count/", Some(&f.token)).await.ok().clone() };
    assert_eq!(badge().await, json!({"unread_count": 3}), "W2-NTF-2: expired and archived out, broadcasts in");
    let key = format!(":1:{}", notify::feed::badge::key(&f.user.id));
    let mut redis = f.core.django_cache.connection().expect("the test cache is up");
    let (cached, ttl): (String, i64) = (redis.get(&key).await.unwrap(), redis.ttl(&key).await.unwrap());
    assert_eq!(cached, "3", "a plain integer, as django-redis stores one");
    assert!((1..=60).contains(&ttl), "{ttl}");
    f.insert(&f.own(70)).await;
    assert_eq!(badge().await["unread_count"], 3, "cached for up to a minute");
    f.call("PATCH", &format!("notification/{first}/read/"), &json!({})).await.ok();
    assert_eq!(badge().await["unread_count"], 3, "a read drops the cache: 4 unread less the one read");
    f.call("PATCH", &format!("notification/{shared}/archive/"), &json!({})).await.ok();
    assert_eq!(badge().await["unread_count"], 2);
    let _: () = redis.set(&key, "41").await.unwrap();
    assert_eq!(badge().await["unread_count"], 41, "Django's cached value is read as is");
}
