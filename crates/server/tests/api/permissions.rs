//! `platform::permission` against the real database and Django's Redis cache,
//! on probe routes. Each test uses its own users and cleans up its own links.

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::get;
use platform::Core;
use platform::auth::AuthUser;
use platform::capability::{Grantee, kind};
use platform::envelope::{ApiResult, ok};
use platform::permission::{Access, PERMISSION_REQUIRED_MESSAGE, Permission, ROLE_REQUIRED_MESSAGE};
use serde_json::json;

use crate::common::{PLAIN, Res, TestApp, adding_accounts, drop_account, grant, pick, reset, throwaway, token};
use crate::extractors::probe_app;

fn permission(name: &str) -> Permission {
    *Permission::ALL.iter().find(|p| p.name() == name).expect("known permission")
}

/// `require`: `"granted"` or Django's 403.
async fn require(State(core): State<Core>, user: AuthUser, Path(name): Path<String>) -> ApiResult {
    core.permissions.require(&user, permission(&name)).await?;
    Ok(ok(&"granted"))
}

/// `require_somewhere`: `"everywhere"`, the sorted IG ids, or Django's 403.
async fn scope(State(core): State<Core>, user: AuthUser, Path(name): Path<String>) -> ApiResult {
    Ok(match core.permissions.require_somewhere(&user, permission(&name)).await? {
        Access::Everywhere => ok(&"everywhere"),
        Access::InIgs(ids) => ok(&ids),
        Access::Nowhere => unreachable!("require_somewhere refuses Nowhere"),
    })
}

async fn app() -> Option<(TestApp, Core)> {
    probe_app(
        Router::new()
            .route("/api/v1/probe/require/{name}/", get(require))
            .route("/api/v1/probe/scope/{name}/", get(scope)),
    )
    .await
}

#[track_caller]
fn denied(res: &Res) {
    assert_eq!(res.status, 403, "{}", res.json);
    assert_eq!(res.json["statusCode"], 403, "a role refusal must not look like a token refusal");
    assert_eq!(res.general(), Some(ROLE_REQUIRED_MESSAGE));
}

#[tokio::test]
async fn location_create_needs_a_verified_active_unrevoked_admins_link() {
    let Some((t, core)) = app().await else { return };
    let user = pick(&t.pool, PLAIN, 300).await;
    reset(&t.pool, &user).await;
    let path = "/api/v1/probe/require/location.create/";
    let tok = token(&user);

    let anon = t.get(path, None).await;
    assert_eq!((anon.status.as_u16(), anon.json["statusCode"].clone()), (403, json!(1000)), "login first");
    denied(&t.get(path, Some(&tok)).await);

    for (verified, active) in [(false, true), (true, false)] {
        grant(&t.pool, &user, "Admins", verified, active).await;
        core.permissions.invalidate(&user.id).await;
        denied(&t.get(path, Some(&tok)).await);
        reset(&t.pool, &user).await;
    }
    grant(&t.pool, &user, "Admins", true, true).await;
    sqlx::query("UPDATE user_role_link SET revoked_at = UTC_TIMESTAMP() WHERE user_id = ? AND created_by = user_id")
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    core.permissions.invalidate(&user.id).await;
    denied(&t.get(path, Some(&tok)).await);
    reset(&t.pool, &user).await;
    for title in ["Associate", "IG Lead", "AI IGLead"] {
        grant(&t.pool, &user, title, true, true).await;
    }
    core.permissions.invalidate(&user.id).await;
    denied(&t.get(path, Some(&tok)).await);

    grant(&t.pool, &user, "Admins", true, true).await;
    core.permissions.invalidate(&user.id).await;
    assert_eq!(t.get(path, Some(&tok)).await.ok(), &json!("granted"));
    reset(&t.pool, &user).await;
}

#[tokio::test]
async fn community_partner_edit_is_scoped_to_led_groups() {
    let Some((t, core)) = app().await else { return };
    let user = pick(&t.pool, PLAIN, 301).await;
    reset(&t.pool, &user).await;
    let path = "/api/v1/probe/scope/community_partner.edit/";
    let tok = token(&user);
    let ig = |code: &'static str| {
        let pool = t.pool.clone();
        async move {
            let (id,): (String,) = sqlx::query_as("SELECT id FROM interest_group WHERE code = BINARY ?")
                .bind(code)
                .fetch_one(&pool)
                .await
                .unwrap();
            id
        }
    };
    let (ai, cloud) = (ig("AI").await, ig("CLOUD").await);

    denied(&t.get(path, Some(&tok)).await);
    // Campus chapter leads and a lead title whose code differs only in case get nothing.
    grant(&t.pool, &user, "AI CampusIGLead", true, true).await;
    grant(&t.pool, &user, "bc IGLead", true, true).await;
    core.permissions.invalidate(&user.id).await;
    denied(&t.get(path, Some(&tok)).await);

    grant(&t.pool, &user, "AI IGLead", true, true).await;
    grant(&t.pool, &user, "CLOUD IGLead", true, true).await;
    core.permissions.invalidate(&user.id).await;
    let mut want = vec![ai, cloud];
    want.sort();
    assert_eq!(t.get(path, Some(&tok)).await.ok(), &json!(want));
    denied(&t.get("/api/v1/probe/require/community_partner.edit/", Some(&tok)).await);

    grant(&t.pool, &user, "Associate", true, true).await;
    core.permissions.invalidate(&user.id).await;
    assert_eq!(t.get(path, Some(&tok)).await.ok(), &json!("everywhere"));
    reset(&t.pool, &user).await;
}

#[tokio::test]
async fn a_django_side_version_bump_ends_the_cached_roles_at_once() {
    let Some((t, core)) = app().await else { return };
    let Some(mut redis) = core.django_cache.connection() else { panic!("tests need Django's Redis on 6390") };
    let user = pick(&t.pool, PLAIN, 302).await;
    reset(&t.pool, &user).await;
    let path = "/api/v1/probe/require/location.create/";
    let tok = token(&user);
    let key = format!(":1:verified_roles:version:{}", user.id.to_lowercase().replace('-', ""));

    denied(&t.get(path, Some(&tok)).await);
    let first: i64 = redis::cmd("GET").arg(&key).query_async(&mut redis).await.expect("a version was created");

    // A role written straight to SQL stays invisible while the version holds (60 s cache)...
    grant(&t.pool, &user, "Admins", true, true).await;
    denied(&t.get(path, Some(&tok)).await);
    // ...and is seen as soon as Django bumps the version (its UserRoleLink signal).
    let _: i64 = redis::cmd("INCR").arg(&key).query_async(&mut redis).await.unwrap();
    assert_eq!(t.get(path, Some(&tok)).await.ok(), &json!("granted"));

    // Rust's own invalidation bumps the same key for Django.
    reset(&t.pool, &user).await;
    core.permissions.invalidate(&user.id).await;
    let after: i64 = redis::cmd("GET").arg(&key).query_async(&mut redis).await.unwrap();
    assert_eq!(after, first + 2);
    denied(&t.get(path, Some(&tok)).await);
}

#[tokio::test]
async fn invalidating_many_users_moves_each_version_on_once() {
    let Some((t, core)) = app().await else { return };
    let Some(mut redis) = core.django_cache.connection() else { panic!("tests need Django's Redis on 6390") };
    let (kept, missing) = (pick(&t.pool, PLAIN, 303).await, pick(&t.pool, PLAIN, 304).await);
    let key = |id: &str| format!(":1:verified_roles:version:{}", id.to_lowercase().replace('-', ""));
    let path = "/api/v1/probe/require/location.create/";
    for user in [&kept, &missing] {
        reset(&t.pool, user).await;
    }
    let (): () = redis::cmd("SET").arg(key(&kept.id)).arg(5).query_async(&mut redis).await.unwrap();
    for user in [&kept, &missing] {
        denied(&t.get(path, Some(&token(user))).await);
        grant(&t.pool, user, "Admins", true, true).await;
    }
    let (): () = redis::cmd("DEL").arg(key(&missing.id)).query_async(&mut redis).await.unwrap();

    let listed = [kept.id.clone(), kept.id.to_uppercase(), missing.id.clone(), kept.id.clone()];
    core.permissions.invalidate_many(&listed).await;
    let version = |id: String| {
        let mut redis = redis.clone();
        async move { redis::cmd("GET").arg(key(&id)).query_async::<Option<i64>>(&mut redis).await.unwrap() }
    };
    assert_eq!(version(kept.id.clone()).await, Some(6), "one bump for three spellings of one user");
    assert!(
        version(missing.id.clone()).await.is_some_and(|v| v > 1_000_000),
        "a missing version starts from the clock"
    );
    for user in [&kept, &missing] {
        assert_eq!(t.get(path, Some(&token(user))).await.ok(), &json!("granted"));
        reset(&t.pool, user).await;
    }
    core.permissions.invalidate_many::<String>(&[]).await;
    core.permissions.invalidate_many(&[&kept.id, &missing.id]).await;
}

#[tokio::test]
async fn discord_moderate_follows_a_capability_grant_as_soon_as_it_commits() {
    let Some((t, core)) = app().await else { return };
    let _accounts = adding_accounts().await;
    let (actor, user) = (throwaway(&t.pool, "dmod-a").await, throwaway(&t.pool, "dmod-u").await);
    let path = "/api/v1/probe/require/discord.moderate/";
    let tok = token(&user);
    let refused = |res: Res| {
        assert_eq!(res.status, 403, "{}", res.json);
        assert_eq!(res.general(), Some(PERMISSION_REQUIRED_MESSAGE), "a capability refusal says so");
    };
    refused(t.get(path, Some(&tok)).await);

    let caps = core.permissions.capabilities();
    let mut ch = caps.change(t.pool.begin().await.unwrap(), &actor.id);
    let id = ch.grant(Grantee::User, kind::DISCORD_MODERATION, &user.id).await.unwrap().unwrap();
    refused(t.get(path, Some(&tok)).await);
    ch.commit().await.unwrap();
    assert_eq!(t.get(path, Some(&tok)).await.ok(), &json!("granted"));

    let mut ch = caps.change(t.pool.begin().await.unwrap(), &actor.id);
    ch.revoke(Grantee::User, &id).await.unwrap().unwrap();
    ch.commit().await.unwrap();
    refused(t.get(path, Some(&tok)).await);
    drop_account(&t.pool, &user).await;
    drop_account(&t.pool, &actor).await;
}
