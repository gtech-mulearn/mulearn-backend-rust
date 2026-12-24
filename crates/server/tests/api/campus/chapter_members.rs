//! `dashboard/campus/ig-chapters/<chapter_id>/join/` and `…/leave/`: the caller's campus must be the
//! chapter's, a join keeps the group rules (active group, the level's cap, level 1; W3-CMP-6) and a leave
//! needs an active chapter (W3-CMP-4).

use campus::chapters::members::{
    ALREADY, GROUP_CLOSED, JOINED, LEFT, NO_ACTIVE_CHAPTER, NO_CHAPTER, NOT_LEARNING, NOT_VERIFIED, OTHER_CAMPUS_JOIN,
    OTHER_CAMPUS_LEAVE,
};
use platform::permission::role;
use serde_json::json;

use super::World;
use super::staff_kit::{at, campus, chapter, group, learn, staff};
use crate::common::{Fixture, Res, TestApp, token};

async fn join(t: &TestApp, user: &Fixture, id: &str) -> Res {
    t.json("POST", &at(&format!("ig-chapters/{id}/join/")), Some(&token(user)), &json!({})).await
}

async fn leave(t: &TestApp, user: &Fixture, id: &str) -> Res {
    t.json("DELETE", &at(&format!("ig-chapters/{id}/leave/")), Some(&token(user)), &json!({})).await
}

/// `user`'s learner links to `ig`: active, unassigned (whole seconds).
async fn links(t: &TestApp, user: &Fixture, ig: &str) -> Vec<(bool, bool)> {
    sqlx::query_as(
        "SELECT is_active, unassigned_at IS NOT NULL AND MICROSECOND(unassigned_at) = 0 FROM user_ig_link
          WHERE user_id = ? AND ig_id = ? AND assignment_type = 'LEARNER'",
    )
    .bind(&user.id)
    .bind(ig)
    .fetch_all(&t.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_member_of_the_chapters_campus_joins_and_leaves() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mj").await;
    let college = campus(&w, "c", "W3ZDMJ").await;
    let other = campus(&w, "o", "W3ZDMJO").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let ig = group(&w, &cl, "g", "W3ZD Join", "W3ZDMJ1", "active").await;
    let closed = group(&w, &cl, "x", "W3ZD Join Closed", "W3ZDMJ2", "inactive").await;
    let id = chapter(&t, &tok, &college, &ig, None).await;
    let shut = chapter(&t, &tok, &college, &closed, None).await;
    let member = w.member("W3ZD Member", &college).await;
    let outsider = w.member("W3ZD Outsider", &other).await;
    let unverified = w.person("W3ZD Unverified").await;
    w.link(&unverified, &college, false, w.ago(2)).await;
    join(&t, &member, "nope").await.assert_bad(NO_ACTIVE_CHAPTER);
    join(&t, &unverified, &id).await.assert_bad(NOT_VERIFIED);
    join(&t, &outsider, &id).await.assert_bad(OTHER_CAMPUS_JOIN);
    join(&t, &member, &shut).await.assert_bad(GROUP_CLOSED);
    assert_eq!(join(&t, &member, &id).await.json["message"]["general"], json!([JOINED]));
    let level: i32 = sqlx::query_scalar(
        "SELECT lv.level_order FROM user_ig_lvl_link l JOIN level lv ON lv.id = l.level_id WHERE l.user_id = ? AND l.ig_id = ?",
    )
    .bind(&member.id)
    .bind(&ig)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(level, 1);
    join(&t, &member, &id).await.assert_bad(ALREADY);
    leave(&t, &outsider, &id).await.assert_bad(OTHER_CAMPUS_LEAVE);
    assert_eq!(leave(&t, &member, &id).await.json["message"]["general"], json!([LEFT]));
    assert_eq!(links(&t, &member, &ig).await, [(false, true)]);
    leave(&t, &member, &id).await.assert_bad(NOT_LEARNING);
    assert_eq!(join(&t, &member, &id).await.json["message"]["general"], json!([JOINED]));
    assert_eq!(links(&t, &member, &ig).await, [(true, false)]);
    t.json("DELETE", &at(&format!("ig-chapters/{id}/")), Some(&tok), &json!({})).await.ok();
    leave(&t, &member, &id).await.assert_bad(NO_CHAPTER);
    join(&t, &member, &id).await.assert_bad(NO_ACTIVE_CHAPTER);
    assert_eq!(links(&t, &member, &ig).await, [(true, false)]);
    w.finish().await;
}

#[tokio::test]
async fn a_join_keeps_the_levels_cap_on_groups() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mc").await;
    let college = campus(&w, "c", "W3ZDMC").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let ig = group(&w, &cl, "g", "W3ZD Capped", "W3ZDMC0", "active").await;
    let id = chapter(&t, &tok, &college, &ig, None).await;
    let busy = w.member("W3ZD Busy", &college).await;
    for n in 1..=3 {
        let g = group(&w, &cl, &format!("g{n}"), &format!("W3ZD Capped {n}"), &format!("W3ZDMC{n}"), "active").await;
        learn(&w, &busy, &g, "LEARNER", true).await;
    }
    join(&t, &busy, &id).await.assert_bad("Cannot join more than 3 interest groups");
    assert_eq!(links(&t, &busy, &ig).await, []);
    w.finish().await;
}
