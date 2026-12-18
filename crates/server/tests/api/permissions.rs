//! `platform::permission` against the real database and Django's Redis cache,
//! on probe routes. Each test uses its own users and cleans up its own links.

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::get;
use platform::Core;
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, ok};
use platform::permission::{Access, Permission, ROLE_REQUIRED_MESSAGE};
use serde_json::json;
use sqlx::MySqlPool;

use crate::common::{Fixture, Res, TestApp, pick, token};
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

/// Active users holding none of the titles these tests grant.
const PLAIN: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id
                    AND (r.title IN ('Admins', 'Associate', 'IG Lead') OR r.title LIKE '% IGLead'
                         OR r.title LIKE '% CampusIGLead'))";

/// The id of the role with this exact title, created when missing.
async fn role(pool: &MySqlPool, title: &str, creator: &str) -> String {
    sqlx::query(
        "INSERT INTO role (id, title, updated_by, updated_at, created_by, created_at)
         SELECT UUID(), ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP() FROM DUAL
         WHERE NOT EXISTS (SELECT 1 FROM role WHERE title = ?)",
    )
    .bind(title)
    .bind(creator)
    .bind(creator)
    .bind(title)
    .execute(pool)
    .await
    .unwrap();
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id, title FROM role WHERE title = ?").bind(title).fetch_all(pool).await.unwrap();
    rows.into_iter().find(|(_, t)| t == title).unwrap_or_else(|| panic!("{title:?} collides with another title")).0
}

pub(crate) async fn grant(pool: &MySqlPool, user: &Fixture, title: &str, verified: bool, active: bool) {
    let role_id = role(pool, title, &user.id).await;
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
         VALUES (UUID(), ?, ?, ?, ?, UTC_TIMESTAMP(), ?, 0)",
    )
    .bind(&user.id)
    .bind(role_id)
    .bind(verified)
    .bind(&user.id)
    .bind(active)
    .execute(pool)
    .await
    .unwrap();
}

/// Removes every role link the tests gave this user.
pub(crate) async fn reset(pool: &MySqlPool, user: &Fixture) {
    sqlx::query(
        "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ?
         AND (r.title IN ('Admins', 'Associate', 'IG Lead') OR r.title LIKE '% IGLead' OR r.title LIKE '% CampusIGLead')",
    )
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

#[track_caller]
fn denied(res: &Res) {
    assert_eq!(res.status, 403, "{}", res.json);
    assert_eq!(res.json["statusCode"], 403, "a role refusal must not look like a token refusal");
    assert_eq!(res.general(), Some(ROLE_REQUIRED_MESSAGE));
}

#[tokio::test]
async fn location_write_needs_a_verified_active_admins_link() {
    let Some((t, core)) = app().await else { return };
    let user = pick(&t.pool, PLAIN, 300).await;
    reset(&t.pool, &user).await;
    let path = "/api/v1/probe/require/location.write/";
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
async fn community_partner_write_is_scoped_to_led_groups() {
    let Some((t, core)) = app().await else { return };
    let user = pick(&t.pool, PLAIN, 301).await;
    reset(&t.pool, &user).await;
    let path = "/api/v1/probe/scope/community_partner.write/";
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
    denied(&t.get("/api/v1/probe/require/community_partner.write/", Some(&tok)).await);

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
    let path = "/api/v1/probe/require/location.write/";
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
