//! The library other crates write notifications with ([`notify::write`]).

use notify::write::{Broadcast, Note, Outbox, Target, broadcast};
use redis::AsyncCommands as _;
use serde_json::json;

use super::Feed;

/// The test's offset into [`super::LONER`] (after the other feed tests').
const WRITER: u32 = 10;

/// The announcement's title, unique to this test.
const ANNOUNCEMENT: &str = "W2 write announcement";

#[tokio::test]
async fn producers_write_personal_rows_and_announcements() {
    let Some(f) = Feed::start(WRITER, "T-WRITE").await else { return };
    let me = f.user.id.as_str();
    let key = format!(":1:{}", notify::feed::badge::key(me));
    let mut redis = f.core.django_cache.connection().expect("the test cache is up");
    let _: () = redis.set(&key, "41").await.unwrap();

    let mut tx = f.t.pool.begin().await.unwrap();
    let mut lost = Outbox::new();
    let note = Note { title: "W lost", description: "rolled back", button: None, url: None, created_by: me };
    lost.personal(&mut tx, &[me], &note).await.unwrap();
    drop((tx, lost));

    let long = "é".repeat(250);
    let note = Note {
        title: "W IG Lead: Web",
        description: &long,
        button: Some("View"),
        url: Some("/interest-groups/ig-1/"),
        created_by: me,
    };
    let mut tx = f.t.pool.begin().await.unwrap();
    let mut out = Outbox::new();
    let gone = "00000000-0000-0000-0000-00000000dead";
    let wrote = out.personal(&mut tx, &[me, me, gone], &note).await.unwrap();
    assert_eq!(wrote, 1, "a recipient named twice gets one row; an account that is gone gets none");
    let cached: Option<String> = redis.get(&key).await.unwrap();
    assert_eq!(cached.as_deref(), Some("41"), "the badge is dropped only after the commit");
    out.commit(tx, &f.core.django_cache).await.unwrap();
    let cached: Option<String> = redis.get(&key).await.unwrap();
    assert_eq!(cached, None);

    let res = f.t.get("notification/?category=SYSTEM", Some(&f.token)).await;
    let rows = res.ok()["results"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1, "the rolled-back row never landed: {rows:?}");
    let row = &rows[0];
    assert_eq!(
        (&row["type"], &row["title"], &row["source"]),
        (&json!("LEGACY"), &json!("W IG Lead: Web"), &json!("personal"))
    );
    assert_eq!(row["description"].as_str().unwrap().chars().count(), 200, "cut to the column's width");
    assert_eq!(row["redirect_url"], "/interest-groups/ig-1/");
    let stored: (Option<String>, Option<String>, String, bool, bool) = sqlx::query_as(
        "SELECT button, url, created_by, is_read <> 0, expires_at IS NULL FROM notification WHERE user_id = ?",
    )
    .bind(me)
    .fetch_one(&f.t.pool)
    .await
    .unwrap();
    assert_eq!(stored, (Some("View".into()), Some("/interest-groups/ig-1/".into()), me.to_owned(), false, true));

    announcement(&f).await;
}

/// An interest group announcement as `create_broadcast` writes it.
async fn announcement(f: &Feed) {
    let me = f.user.id.as_str();
    crate::common::drop_broadcasts(&f.t.pool, "b.created_by = ? AND b.title = ?", &[me, ANNOUNCEMENT]).await;
    let ig: String =
        sqlx::query_scalar("SELECT id FROM interest_group ORDER BY id LIMIT 1").fetch_one(&f.t.pool).await.unwrap();
    let text = "x".repeat(320);
    let mut conn = f.t.pool.acquire().await.unwrap();
    let id =
        broadcast(&mut conn, &Broadcast::plain(ANNOUNCEMENT, &text, Target::InterestGroup(&ig), me)).await.unwrap();
    let row: (String, Option<String>, String, Option<String>, Option<String>, i64, i64) = sqlx::query_as(
        "SELECT target_type, target_id, category, notif_type, actor_id, TIMESTAMPDIFF(DAY, created_at, expires_at), \
         CHAR_LENGTH(description) FROM broadcast_notification WHERE id = ?",
    )
    .bind(&id)
    .fetch_one(&f.t.pool)
    .await
    .unwrap();
    assert_eq!(row, ("interest_group".into(), Some(ig), "SYSTEM".into(), None, Some(me.to_owned()), 7, 300));
    assert_eq!(id.len(), 32, "Django's uuid hex");
    crate::common::drop_broadcasts(&f.t.pool, "b.created_by = ? AND b.title = ?", &[me, ANNOUNCEMENT]).await;
}
