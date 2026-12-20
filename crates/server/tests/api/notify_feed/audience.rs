//! Which broadcasts reach whom: every `target_type`.

use chrono::{Duration, Utc};

use super::{Feed, GLOBAL, LONER, private_event, shown};
use crate::common::{Pending, pick};

/// The loner offset whose user creates the co-owned event.
const OWNER: u32 = 9;

/// Users with a verified organisation that has a chapter of an IG they
/// learn in (on `user u`).
const MEMBER: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL AND EXISTS (
    SELECT 1 FROM user_organization_link l JOIN campus_ig_chapter c ON c.org_id = l.org_id
    JOIN user_ig_link g ON g.ig_id = c.ig_id AND g.user_id = l.user_id
    WHERE l.user_id = u.id AND l.verified = 1 AND g.assignment_type = 'LEARNER' AND g.is_active = 1)";

/// Users with an active IG link that is not LEARNER, and no LEARNER link
/// to that IG (on `user u`).
const NOT_LEARNER: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL AND EXISTS (
    SELECT 1 FROM user_ig_link g WHERE g.user_id = u.id AND g.is_active = 1 AND g.assignment_type <> 'LEARNER'
      AND NOT EXISTS (SELECT 1 FROM user_ig_link h WHERE h.user_id = u.id AND h.ig_id = g.ig_id
                      AND h.assignment_type = 'LEARNER' AND h.is_active = 1))";

async fn one(pool: &sqlx::MySqlPool, sql: &str, user: &str) -> String {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).bind(user).fetch_one(pool).await.unwrap()
}

/// Three private events of `owner`'s: one `user` is interested in, one
/// `user` co-owns, and one `user` has nothing to do with.
async fn events(pool: &sqlx::MySqlPool, user: &str, owner: &str) -> (String, String, String) {
    let interested = private_event(pool, owner).await;
    sqlx::query("INSERT INTO events_interest (id, event_id, user_id, expressed_at) VALUES (?, ?, ?, NOW())")
        .bind(format!("ntf-{}", super::hex_id()))
        .bind(&interested)
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    let co_owned = private_event(pool, owner).await;
    sqlx::query(
        "INSERT INTO events_connection (id, event_id, entity_type, entity_id, created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, 'co_owner', ?, ?, ?, NOW(), NOW())",
    )
    .bind(format!("ntf-{}", super::hex_id()))
    .bind(&co_owned)
    .bind(user)
    .bind(owner)
    .bind(owner)
    .execute(pool)
    .await
    .unwrap();
    (interested, co_owned, private_event(pool, owner).await)
}

#[tokio::test]
async fn each_target_type_reaches_its_audience() {
    let _all = GLOBAL.write().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let (member, owner) = (pick(&t.pool, MEMBER, 0).await, pick(&t.pool, LONER, OWNER).await);
    super::clean(&t.pool, &owner.id, "T-AUDIENCE").await;
    let f = Feed::with(t, core, member, "T-AUDIENCE").await;
    let pool = &f.t.pool;
    let orgs = "SELECT org_id FROM user_organization_link WHERE user_id = ? AND verified = 1";
    let learns = "SELECT ig_id FROM user_ig_link WHERE user_id = ? AND assignment_type = 'LEARNER' AND is_active = 1";
    let chapter: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM campus_ig_chapter WHERE org_id IN ({orgs}) AND ig_id IN ({learns}) ORDER BY id LIMIT 1"
    )))
    .bind(&f.user.id)
    .bind(&f.user.id)
    .fetch_one(pool)
    .await
    .unwrap();
    let org = one(pool, &format!("{orgs} ORDER BY org_id LIMIT 1"), &f.user.id).await;
    let ig = one(pool, &format!("{learns} ORDER BY ig_id LIMIT 1"), &f.user.id).await;
    let other_org =
        one(pool, &format!("SELECT id FROM organization WHERE id NOT IN ({orgs}) LIMIT 1"), &f.user.id).await;
    let other_ig =
        one(pool, &format!("SELECT id FROM interest_group WHERE id NOT IN ({learns}) LIMIT 1"), &f.user.id).await;
    let other_chapter =
        one(pool, &format!("SELECT id FROM campus_ig_chapter WHERE org_id NOT IN ({orgs}) LIMIT 1"), &f.user.id).await;

    let (interested, co_owned, not_interested) = events(pool, &f.user.id, &owner.id).await;

    let reach = [
        ("campus", org.as_str()),
        ("interest_group", ig.as_str()),
        ("campus_ig", chapter.as_str()),
        ("event_interest", interested.as_str()),
        ("event_coowners", co_owned.as_str()),
        ("event_coowners", f.event.as_str()),
    ];
    let mut seen = Vec::new();
    for (i, target) in reach.iter().enumerate() {
        seen.push(shown(&f.broadcast(*target, i as i64, false).await));
    }
    let miss = [
        ("campus", other_org.as_str()),
        ("interest_group", other_ig.as_str()),
        ("campus_ig", other_chapter.as_str()),
        ("event_interest", not_interested.as_str()),
        ("event_coowners", not_interested.as_str()),
    ];
    for target in miss {
        f.broadcast(target, 50, false).await;
    }
    // A global broadcast that expires on its own soon, should this test stop early.
    let global = super::hex_id();
    sqlx::query(
        "INSERT INTO broadcast_notification (id, title, description, target_type, created_by, created_at, expires_at, category)
         VALUES (?, 'T global', 'everyone', 'global', ?, ?, ?, 'T-AUDIENCE')",
    )
    .bind(&global)
    .bind(&f.user.id)
    .bind(f.base + Duration::seconds(60))
    .bind(Utc::now().naive_utc() + Duration::seconds(20))
    .execute(pool)
    .await
    .unwrap();
    seen.push(shown(&global));
    seen.reverse();
    assert_eq!(f.ids("").await, seen, "campus, IG (learners), chapter, interest, co-owner, creator, global");

    let learner_not = pick(pool, NOT_LEARNER, 0).await;
    let mentored: String = sqlx::query_scalar(
        "SELECT g.ig_id FROM user_ig_link g WHERE g.user_id = ? AND g.is_active = 1 AND g.assignment_type <> 'LEARNER'
           AND NOT EXISTS (SELECT 1 FROM user_ig_link h WHERE h.user_id = g.user_id AND h.ig_id = g.ig_id
                           AND h.assignment_type = 'LEARNER' AND h.is_active = 1)
         ORDER BY g.ig_id LIMIT 1",
    )
    .bind(&learner_not.id)
    .fetch_one(pool)
    .await
    .unwrap();
    let ig_news = f.broadcast(("interest_group", &mentored), 70, false).await;
    let res = f.t.get("notification/?category=T-AUDIENCE", Some(&crate::common::token(&learner_not))).await;
    let ids: Vec<&str> = res.ok()["results"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&shown(&global).as_str()), "{ids:?}");
    assert!(!ids.contains(&shown(&ig_news).as_str()), "an IG's mentors and leads do not get its broadcasts (W2-NTF-6)");

    sqlx::query("DELETE FROM broadcast_notification WHERE id = ?").bind(&global).execute(pool).await.unwrap();
}
