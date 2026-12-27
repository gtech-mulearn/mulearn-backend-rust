//! Reads outside the editor that name role holders skip links taken back
//! or expired (ACC-6): the user directory's role filter, the leaderboard's
//! peer groups and an event's campus reviewers. The public enablers list
//! is checked in `site_enablers`.

use super::Access;
use crate::common::{Fixture, token};

/// Whether the directory finds `user` among holders of `title`.
async fn found(s: &Access, user: &Fixture, title: &str) -> bool {
    let res = s.app.get(&format!("dashboard/user/search/?role={title}&search={}", user.muid), Some(&token(user))).await;
    res.ok()["data"].as_array().unwrap().iter().any(|r| r["id"] == user.id.as_str())
}

#[tokio::test]
async fn reads_of_role_holders_skip_links_taken_back_or_expired() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let enabler = s.role_titled("Enabler").await;
    let org: String =
        sqlx::query_scalar("SELECT id FROM organization ORDER BY id LIMIT 1").fetch_one(&s.pool).await.unwrap();
    let (live, revoked, expired) = (s.user("acc-x-live").await, s.user("acc-x-back").await, s.user("acc-x-end").await);
    for user in [&live, &revoked, &expired] {
        s.link(user, &enabler, None).await;
        sqlx::query(
            "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
             VALUES (UUID(), ?, ?, 1, ?, UTC_TIMESTAMP())",
        )
        .bind(&user.id)
        .bind(&org)
        .bind(&user.id)
        .execute(&s.pool)
        .await
        .unwrap();
    }
    s.change(&revoked, "UPDATE user_role_link SET revoked_at = UTC_TIMESTAMP(), is_active = 0 WHERE user_id = ?").await;
    s.change(&expired, "UPDATE user_role_link SET expires_at = UTC_TIMESTAMP() - INTERVAL 1 MINUTE WHERE user_id = ?")
        .await;

    let listed =
        [found(&s, &live, "Enabler").await, found(&s, &revoked, "Enabler").await, found(&s, &expired, "Enabler").await];
    assert_eq!(listed, [true, false, false], "the directory's role filter");

    let staff = leaderboard::repo::staff_links(&s.pool).await.unwrap();
    let peers =
        [&live, &revoked, &expired].map(|u| staff.iter().any(|(id, title, _)| *id == u.id && title == "Enabler"));
    assert_eq!(peers, [true, false, false], "the leaderboard's peer groups");

    let reviewers: Vec<String> =
        sqlx::query_scalar(events::dash::notice::CAMPUS_REVIEWERS).bind(&org).fetch_all(&s.pool).await.unwrap();
    let asked = [&live, &revoked, &expired].map(|u| reviewers.contains(&u.id));
    assert_eq!(asked, [true, false, false], "an event's campus reviewers");
    s.finish().await;
}
