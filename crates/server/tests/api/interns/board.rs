//! The leaderboard: verified members only (F-Q3, W4-INT-7), suspended
//! people off it and ties broken by name then id (W4-INT-24), its own pager,
//! and the overview's top three.

use serde_json::{Value, json};

use super::{Cast, I, karma, start, today};
use crate::common::{grant, put_picture, suspended};

/// Far above any seeded intern's karma, so the test's people lead.
const LOTS: i32 = 1_000_000;

#[tokio::test]
async fn the_board_ranks_only_verified_unsuspended_members() {
    let Some((t, core)) = start().await else { return };
    // Account 5 ranks fourth, so the first page of three always has a next
    // page, whatever other tests leave on the board.
    let mut cast = Cast::new(&t.pool, "lbd", 6).await;
    let team = cast.team(&t.pool, true).await;
    for i in [0, 1, 3, 4, 5] {
        cast.join(&t.pool, &core, i, &team, false).await;
    }
    // Account 2 has a membership row but only an unverified Intern link.
    sqlx::query(
        "INSERT INTO user_intern_team_link (id, user_id, team_id, intern_status, is_current, join_date, end_date,
                                            created_by, created_at, updated_by, updated_at)
         VALUES (UUID(), ?, ?, 'ACTIVE', 1, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(cast.id(2))
    .bind(&team)
    .bind(today())
    .bind(today())
    .bind(&cast.admin.id)
    .bind(&cast.admin.id)
    .execute(&t.pool)
    .await
    .unwrap();
    grant(&t.pool, &cast.users[2], "Intern", false, true).await;
    for (i, extra) in [(0, 3), (1, 2), (2, 1), (3, 0), (4, 0), (5, -1)] {
        karma(&t.pool, &cast, i, LOTS + extra, None).await;
    }
    suspended(&t.pool, cast.id(1), true).await;
    put_picture(&t.media, "profile", cast.id(0));

    let res = t.get(&format!("{I}/leaderboard/?page=1&page_size=3"), Some(cast.tok(0))).await;
    let body = res.ok().clone();
    let ids: Vec<&str> = body["data"].as_array().unwrap().iter().map(|r| r["user_id"].as_str().unwrap()).collect();
    assert_eq!(ids, [cast.id(0), cast.id(3), cast.id(4)]);
    let first = &body["data"][0];
    let keys: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["user_id", "full_name", "muid", "status", "team", "guild", "karma", "rank", "profile_pic"]);
    assert_eq!(
        (first["rank"].clone(), first["karma"].clone(), first["guild"].clone()),
        (json!(1), json!(LOTS + 3), json!(cast.team_name(0)))
    );
    assert!(first["profile_pic"].as_str().unwrap().ends_with(&format!("{}.png", cast.id(0))));
    assert_eq!((body["data"][1]["rank"].clone(), body["data"][1]["profile_pic"].clone()), (json!(2), Value::Null));
    assert_eq!(
        (body["pagination"]["isPrev"].clone(), body["pagination"]["isNext"].clone()),
        (json!(false), json!(true))
    );

    let me = t.get(&format!("{I}/leaderboard/me/"), Some(cast.tok(4))).await;
    assert_eq!(me.ok(), &json!({"rank": 3, "karma": LOTS}));
    let top = t.get(&format!("{I}/overview/leaderboard/top/"), Some(cast.tok(0))).await;
    let top = top.ok().as_array().unwrap().clone();
    assert_eq!(
        top.iter().map(|r| r["user_id"].as_str().unwrap()).collect::<Vec<_>>(),
        [cast.id(0), cast.id(3), cast.id(4)]
    );
    let keys: Vec<&str> = top[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["user_id", "full_name", "team", "guild", "karma", "rank"]);

    for bad in ["page=x", "page_size=", "page=1.5"] {
        t.get(&format!("{I}/leaderboard/?{bad}"), Some(cast.tok(0)))
            .await
            .assert_bad("page and page_size must be numbers.");
    }
    let far = t.get(&format!("{I}/leaderboard/?page=100000&page_size=500"), Some(cast.tok(0))).await;
    assert_eq!((far.ok()["data"].clone(), far.ok()["pagination"]["nextPage"].clone()), (json!([]), Value::Null));
    cast.finish(&t.pool).await;
}
