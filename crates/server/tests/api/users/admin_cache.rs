//! Admin user edits refresh what others cache: the edited user's roles,
//! here and in Django, and Django's IG lists when the user's groups change.

use axum::http::StatusCode;
use platform::django_cache::{DjangoCache, IG_LIST_VERSION};
use platform::permission::role::ADMINS;
use serde_json::json;

use super::{U, bare, lock, strip};
use crate::common::{Pending, admin, token};

#[tokio::test]
async fn an_edit_refreshes_the_role_and_group_caches() {
    // Django's cache in a Redis database of this test's own, so the IG-list
    // version counts only this test's edits.
    let Some(pending) = Pending::new(&[("MULEARN_RS_DJANGO_CACHE_REDIS", "redis://127.0.0.1:6390/3")]).await else {
        return;
    };
    let core = pending.core().await;
    let t = pending.start().await;
    let _lock = lock().await;
    let user = bare(&t.pool, 26).await;
    let tok = token(&admin(&t.pool).await);
    let path = format!("{U}/{}/", user.id);
    let Some(mut redis) = core.django_cache.connection() else { panic!("tests need Django's Redis on 6390") };
    let key = DjangoCache::key(IG_LIST_VERSION);
    let (): () = redis::cmd("SET").arg(&key).arg(41).query_async(&mut redis).await.unwrap();
    let version = || {
        let (mut redis, key) = (redis.clone(), key.clone());
        async move { redis::cmd("GET").arg(&key).query_async::<i64>(&mut redis).await.unwrap() }
    };
    // The user's roles are read once and cached: none, so no user management.
    let own = token(&user);
    assert_eq!(t.get(&path, Some(&own)).await.status, StatusCode::FORBIDDEN);

    let held: Vec<String> = sqlx::query_scalar("SELECT ig_id FROM user_ig_link WHERE user_id = ? ORDER BY id")
        .bind(&user.id)
        .fetch_all(&t.pool)
        .await
        .unwrap();
    let extra: String = sqlx::query_scalar(
        "SELECT g.id FROM interest_group g WHERE NOT EXISTS (SELECT 1 FROM user_ig_link l WHERE l.ig_id = g.id AND l.user_id = ?)
          ORDER BY g.id LIMIT 1",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let max = usize::from(platform::ig_limits::for_user(&t.pool, &user.id).await.unwrap());
    let mut igs: Vec<String> = held.iter().take(max - 1).cloned().collect();
    igs.push(extra);
    let admins: String =
        sqlx::query_scalar("SELECT id FROM role WHERE title = ?").bind(ADMINS).fetch_one(&t.pool).await.unwrap();
    let body = json!({"roles": [admins], "interest_groups": igs});
    t.json("PATCH", &path, Some(&tok), &body).await.ok();
    assert_eq!(version().await, 42, "a new group: Django rebuilds its IG lists");
    assert_eq!(t.get(&path, Some(&own)).await.status, StatusCode::OK, "the new role counts at once");
    t.json("PATCH", &path, Some(&tok), &body).await.ok();
    assert_eq!(version().await, 42, "the same groups: nothing to rebuild");
    t.json("PATCH", &path, Some(&tok), &json!({"interest_groups": held})).await.ok();
    assert_eq!(version().await, 43);

    let (): () = redis::cmd("DEL").arg(&key).query_async(&mut redis).await.unwrap();
    sqlx::query("DELETE FROM system_action_log WHERE entity_id = ?").bind(&user.id).execute(&t.pool).await.unwrap();
    strip(&t.pool, &user).await;
}
