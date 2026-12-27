//! Decisions from the grant tables: per action, per interest group, with
//! expiry, and only where the access source says so.

use axum::body::Body;
use platform::django_cache::DjangoCache;
use platform::permission::{Access as Decision, AccessConfig, Permission, Permissions, ROLE_REQUIRED_MESSAGE};
use serde_json::json;

use super::Access;
use crate::common::{Fixture, request, token};

const VOUCHERS: &str = "/api/v1/dashboard/karma-voucher/";
const LOCATIONS: &str = "/api/v1/dashboard/location/countries/";

/// A role granting `permission` everywhere, held by a fresh user.
async fn holder(s: &mut Access, tag: &str, permission: &str) -> (Fixture, String) {
    let user = s.user(tag).await;
    let role = s.role(&format!("Access test {tag} {}", &user.id[..8]), "none").await;
    s.grant_role(&role, permission, "everywhere").await;
    s.link(&user, &role, None).await;
    (user, role)
}

#[tokio::test]
async fn grants_decide_each_action_of_a_split_area() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let (viewer, _) = holder(&mut s, "acc-view", "voucher.view").await;
    let t = token(&viewer);
    assert_eq!(s.app.get(VOUCHERS, Some(&t)).await.status, 200, "voucher.view lists");
    let create = s.app.json("POST", VOUCHERS, Some(&t), &json!({})).await;
    assert_eq!((create.status.as_u16(), create.general()), (403, Some(ROLE_REQUIRED_MESSAGE)), "but does not create");

    let direct = "INSERT INTO user_grant (id, user_id, permission, scope_rule, reason, expires_at, created_at)
                  VALUES (UUID(), ?, 'voucher.create', 'everywhere', 'test', UTC_TIMESTAMP() - INTERVAL 1 MINUTE,
                          UTC_TIMESTAMP())";
    s.change(&viewer, direct).await;
    assert_eq!(s.app.json("POST", VOUCHERS, Some(&t), &json!({})).await.status, 403, "an expired direct grant");
    s.change(&viewer, "UPDATE user_grant SET expires_at = UTC_TIMESTAMP() + INTERVAL 1 HOUR WHERE user_id = ?").await;
    assert_eq!(
        s.app.json("POST", VOUCHERS, Some(&t), &json!({})).await.status,
        400,
        "passes the check, fails the form"
    );

    s.change(&viewer, "UPDATE user_role_link SET expires_at = UTC_TIMESTAMP() - INTERVAL 1 MINUTE WHERE user_id = ?")
        .await;
    assert_eq!(s.app.get(VOUCHERS, Some(&t)).await.status, 403, "an expired link holds nothing");
    s.finish().await;
}

#[tokio::test]
async fn code_and_shadow_sources_ignore_the_grant_tables() {
    for source in ["code", "shadow"] {
        let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", source)]).await else { return };
        let (viewer, _) = holder(&mut s, "acc-code", "voucher.view").await;
        assert_eq!(s.app.get(VOUCHERS, Some(&token(&viewer))).await.status, 403, "{source}");
        s.finish().await;
    }
}

#[tokio::test]
async fn grant_areas_switch_only_their_areas() {
    let settings = [("MULEARN_RS_ACCESS_SOURCE", "grants"), ("MULEARN_RS_ACCESS_GRANT_AREAS", "location")];
    let Some(mut s) = Access::start(&settings).await else { return };
    let (user, role) = holder(&mut s, "acc-area", "location.view").await;
    s.grant_role(&role, "voucher.view", "everywhere").await;
    let t = token(&user);
    assert_eq!(s.app.get(LOCATIONS, Some(&t)).await.status, 200, "location decided by the grants");
    assert_eq!(s.app.get(VOUCHERS, Some(&t)).await.status, 403, "voucher still decided by the code");
    s.finish().await;
}

#[tokio::test]
async fn assigned_grants_reach_the_link_group_or_the_title_code() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "grants")]).await else { return };
    let ((ig_a, _), (ig_b, code_b)) = (s.ig().await, s.ig().await);
    let edit = |ig: &str| format!("/api/v1/dashboard/ig/get/{ig}/");
    let patch = |path: String, t: &str| {
        request("PATCH", &path, Some(t)).header("content-type", "application/json").body(Body::from("{")).unwrap()
    };
    let lead = s.user("acc-ig").await;
    let t = token(&lead);
    // A new group-scoped role: the link names its group.
    let mentor = s.role(&format!("Group Editor {}", &lead.id[..8]), "ig").await;
    s.grant_role(&mentor, "ig.edit", "assigned").await;
    s.link(&lead, &mentor, Some(&ig_a)).await;
    assert_eq!(s.app.call(patch(edit(&ig_a), &t)).await.status, 400, "may edit the linked group (bad body)");
    assert_eq!(s.app.call(patch(edit(&ig_b), &t)).await.status, 403, "not another");
    // A title-coded lead role whose link has no group: the title's code names it.
    let coded = s.role(&format!("{code_b} IGLead"), "ig").await;
    s.grant_role(&coded, "ig.edit", "assigned").await;
    s.link(&lead, &coded, None).await;
    assert_eq!(s.app.call(patch(edit(&ig_b), &t)).await.status, 400, "the code's group");
    s.finish().await;
}

#[tokio::test]
async fn shadow_answers_from_the_code_and_counts_where_the_grants_differ() {
    let Some(mut s) = Access::start(&[("MULEARN_RS_ACCESS_SOURCE", "shadow")]).await else { return };
    // The test runtime runs on one thread, so a thread-local recorder sees the app's counter.
    let recorder = metrics_exporter_prometheus::PrometheusBuilder::new().build_recorder();
    let handle = recorder.handle();
    let _local = metrics::set_default_local_recorder(&recorder);
    let (viewer, _) = holder(&mut s, "acc-shadow", "voucher.view").await;
    let t = token(&viewer);
    assert_eq!(s.app.get(VOUCHERS, Some(&t)).await.status, 403, "the code decides");
    assert_eq!(s.app.get(LOCATIONS, Some(&t)).await.status, 403, "where both agree");
    let scraped = handle.render();
    assert!(scraped.contains(r#"mulearn_access_shadow_mismatches_total{permission="voucher.view"} 1"#), "{scraped}");
    assert!(!scraped.contains(r#"permission="location.view""#), "agreement is not counted: {scraped}");
    s.finish().await;
}

async fn voucher_view(permissions: &Permissions, user: &Fixture) -> Decision {
    permissions.effective(&user.id).await.unwrap().access(Permission::VoucherView)
}

#[tokio::test]
async fn without_redis_a_process_still_drops_its_own_cached_grants() {
    let Some(mut s) = Access::start(&[]).await else { return };
    let grants = AccessConfig::parse(Some("grants"), None).unwrap();
    let alone = Permissions::new(s.pool.clone(), DjangoCache::default()).with_config(grants);
    let user = s.user("acc-alone").await;
    assert_eq!(voucher_view(&alone, &user).await, Decision::Nowhere);
    let role = s.role(&format!("Access test alone {}", &user.id[..8]), "none").await;
    s.link(&user, &role, None).await;
    s.grant_role(&role, "voucher.view", "everywhere").await;
    alone.grants_changed().await;
    assert_eq!(voucher_view(&alone, &user).await, Decision::Everywhere, "a grant change reloads at once");
    s.change(&user, "UPDATE user_role_link SET revoked_at = UTC_TIMESTAMP() WHERE user_id = ?").await;
    alone.invalidate(&user.id).await;
    assert_eq!(voucher_view(&alone, &user).await, Decision::Nowhere, "so does a link change");
    s.finish().await;
}
