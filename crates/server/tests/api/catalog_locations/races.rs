//! Writes racing each other: a delete against an insert that uses the row,
//! a create against a delete of its parent, the same country added at once.

use std::time::Duration;

use axum::http::StatusCode;
use catalog::locations::Level;
use serde_json::json;
use sqlx::MySqlPool;

use super::{L, admin, cleanup, fields, id_named, seeded};
use crate::common::{TestApp, at_once, token};

/// The connection id of `conn`, to find the locks its transaction holds.
async fn connection_id(conn: &mut sqlx::MySqlConnection) -> u64 {
    sqlx::query_scalar("SELECT CONNECTION_ID()").fetch_one(conn).await.unwrap()
}

/// Returns once some statement waits for a lock held by the transaction
/// open on connection `holder`; fails after five seconds. Reads
/// `performance_schema`, which is live (`information_schema.innodb_trx` is a
/// snapshot refreshed every 0.1 s).
async fn blocked_on(pool: &MySqlPool, holder: u64) {
    for _ in 0..100 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM performance_schema.data_lock_waits w
             JOIN performance_schema.threads th ON th.THREAD_ID = w.BLOCKING_THREAD_ID
             WHERE th.PROCESSLIST_ID = ?",
        )
        .bind(holder)
        .fetch_one(pool)
        .await
        .unwrap();
        if waiting > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nothing waited for connection {holder}");
}

/// An insert that uses a district holds a lock on it until it commits; the
/// delete waits for it, then sees the new row and refuses (ADR 0023).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_waits_for_an_insert_that_uses_the_row() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = "w1-loc-r-";
    // No other test reads `hackathon`, so its row disturbs no one.
    sqlx::query("DELETE FROM hackathon WHERE title = 'w1-loc-r-hackathon'").execute(pool).await.unwrap();
    cleanup(pool, mark).await;
    let admin = admin(pool).await;
    let zone = seeded(pool, "id", Level::Zone, "TRUE").await;
    let district = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO district (id, name, zone_id, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&district)
    .bind(format!("{mark}district"))
    .bind(&zone)
    .bind(&admin.id)
    .bind(&admin.id)
    .execute(pool)
    .await
    .unwrap();

    let mut insert = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO hackathon (id, title, district_id, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), 'w1-loc-r-hackathon', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&district)
    .bind(&admin.id)
    .bind(&admin.id)
    .execute(&mut *insert)
    .await
    .unwrap();
    let holder = connection_id(&mut insert).await;
    let delete = t.spawn_json("DELETE", &format!("{L}/districts/{district}/"), Some(&token(&admin)), &json!({}));
    blocked_on(pool, holder).await;
    insert.commit().await.unwrap();
    delete.await.unwrap().assert_bad("This district is in use (hackathons: 1) and cannot be deleted.");

    sqlx::query("DELETE FROM hackathon WHERE title = 'w1-loc-r-hackathon'").execute(pool).await.unwrap();
    cleanup(pool, mark).await;
}

/// A write reads its parent `FOR SHARE`: while a delete of the parent is
/// open, the create waits for it, then answers DRF's "Invalid pk" (without
/// the lock it passed the check and failed on the foreign key, a 500).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_waits_for_a_delete_of_its_parent() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = "w1-loc-p-";
    cleanup(pool, mark).await;
    let admin = admin(pool).await;
    let tok = token(&admin);
    // A country of its own, so the seed's counts do not move.
    t.json("POST", &format!("{L}/countries/"), Some(&tok), &json!({"label": format!("{mark}land")})).await.ok();
    let country = id_named(pool, Level::Country, &format!("{mark}land")).await;
    let res = t
        .json(
            "POST",
            &format!("{L}/states/"),
            Some(&tok),
            &json!({"label": format!("{mark}state"), "country": country}),
        )
        .await;
    res.ok();
    let state = id_named(pool, Level::State, &format!("{mark}state")).await;

    let mut delete = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM state WHERE id = ?").bind(&state).execute(&mut *delete).await.unwrap();
    let holder = connection_id(&mut delete).await;
    let body = json!({"label": format!("{mark}zone"), "state": state});
    let create = t.spawn_json("POST", &format!("{L}/zones/"), Some(&tok), &body);
    blocked_on(pool, holder).await;
    delete.commit().await.unwrap();
    let want = json!({"state": [format!("Invalid pk \"{state}\" - object does not exist.")]});
    fields(&create.await.unwrap(), &want);
    cleanup(pool, mark).await;
}

/// Country names stay unique when two admins add the same one at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_country_added_at_once_is_saved_once() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = "w1-loc-u-";
    cleanup(pool, mark).await;
    let tok = token(&admin(pool).await);
    for round in 0..5 {
        let name = format!("{mark}land{round}");
        let requests = (0..4).map(|_| (tok.clone(), json!({"label": name}))).collect();
        let statuses = at_once(&t, "POST", &format!("{L}/countries/"), requests).await;
        let saved = statuses.iter().filter(|s| **s == StatusCode::OK).count();
        assert_eq!(saved, 1, "round {round}: {statuses:?}");
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM country WHERE name = ?")
            .bind(&name)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(rows, 1, "round {round}");
    }
    cleanup(pool, mark).await;
}
