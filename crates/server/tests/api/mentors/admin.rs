//! The Admin's own routes: `admin/assign/` grants through the one grant
//! helper (Q2) and re-approves only a non-revoked application (Q3);
//! `admin/assign/{muid}/` revokes through the one revoke helper;
//! deactivation hides the mentor (Q5) and keeps the grants.

use serde_json::json;

use super::{
    M, Team, actions, app_state, apps_of, grants, holds_mentor_role, ig, ig_links, mentor, notes, profile, role_sync,
};
use crate::common::{TestApp, adding_accounts, admin, fraction, token};
use crate::companies::{coded, fields};
use crate::projects::assert_failure;

#[tokio::test]
async fn an_admin_assignment_grants_each_user_and_a_revoked_application_stays_final() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "asg", 2).await;
    let boss = admin(&t.pool).await;
    let tok = token(&boss);
    let (g, _) = ig(&t.pool, 5).await;
    let me = team.user(1);
    // An earlier revoked application of the same tier is not re-approved.
    let old = super::application(&t.pool, me, me, "IG_MENTOR", "GRANT_REVOKED", None, &[&g]).await;
    let path = format!("{M}/admin/assign/");
    let muids = [team.user(0).muid.clone(), me.muid.clone()];
    let sent = json!({"user_muids": muids, "mentor_tier": "IG_MENTOR", "ig_ids": [g], "about": "Assigned"});
    let res = t.json("POST", &path, Some(&tok), &sent).await;
    assert_eq!(res.ok(), &json!({"assigned_user_muids": muids}));
    assert_eq!(res.general(), Some("Mentors assigned successfully."));
    for i in 0..2 {
        let apps = apps_of(&t.pool, team.id(i)).await;
        let approved: Vec<_> = apps.iter().filter(|a| a.1 == "APPROVED").collect();
        assert_eq!(approved.len(), 1, "{apps:?}");
        let id = approved[0].0.clone();
        assert_eq!(grants(&t.pool, &id).await, [("IG_MENTOR".to_owned(), Some(g.clone()), true)]);
        assert!(holds_mentor_role(&t.pool, team.id(i)).await);
        assert_eq!(ig_links(&t.pool, team.id(i)).await, [(g.clone(), true)]);
        let boss_name: String = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
            .bind(&boss.id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
        let remarks = format!("Admin {boss_name} directly assigned {} as a IG_MENTOR.", team.name(i));
        assert_eq!(actions(&t.pool, team.id(i)).await, [("MENTOR_VERIFY".to_owned(), id, Some(remarks))]);
        t.upstream.wait_for_hook(&role_sync(team.id(i))).await;
    }
    assert_eq!(app_state(&t.pool, &old).await.0, "GRANT_REVOKED");
    let about: Option<String> = sqlx::query_scalar("SELECT about FROM user_mentor WHERE user_id = ?")
        .bind(team.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(about.as_deref(), Some("Assigned"));
    // Refusals.
    let res = t
        .json(
            "POST",
            &path,
            Some(&tok),
            &json!({"user_muids": ["nobody-w4c@mulearn"], "mentor_tier": "IG_MENTOR", "ig_ids": [g]}),
        )
        .await;
    fields(
        &res,
        json!({"user_muids": ["The following muids are invalid or belong to suspended users: nobody-w4c@mulearn"]}),
    );
    let res = t.json("POST", &path, Some(&tok), &json!({"user_muids": [muids[0]], "mentor_tier": "IG_MENTOR"})).await;
    fields(&res, json!({"ig_ids": ["ig_ids (non-empty list) is required for IG_MENTOR."]}));
    let res =
        t.json("POST", &path, Some(&tok), &json!({"user_muids": [muids[0]], "mentor_tier": "CAMPUS_MENTOR"})).await;
    fields(&res, json!({"org_id": ["org_id is required for CAMPUS_MENTOR."]}));
    let many: Vec<String> = (0..1001).map(|i| format!("m{i}@mulearn")).collect();
    let res = t.json("POST", &path, Some(&tok), &json!({"user_muids": many, "mentor_tier": "MENTOR"})).await;
    fields(&res, json!({"user_muids": ["At most 1000 users per request."]}));
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn an_admin_revoke_ends_every_approval_of_the_user() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "arv", 2).await;
    let tok = token(&admin(&t.pool).await);
    let (g, _) = ig(&t.pool, 5).await;
    let (ig_app, _) = mentor(&t.pool, team.user(0), "IG_MENTOR", &g, Some(true)).await;
    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, assignment_type, is_active, created_by, created_at)
         VALUES (UUID(), ?, ?, 'MENTOR', 1, ?, UTC_TIMESTAMP())",
    )
    .bind(team.id(0))
    .bind(&g)
    .bind(team.id(0))
    .execute(&t.pool)
    .await
    .unwrap();
    let path = |muid: &str| format!("{M}/admin/assign/{muid}/");
    let res = t.json("DELETE", &path("nobody-w4c@mulearn"), Some(&tok), &json!({})).await;
    coded(&res, 404, "No user found with muid 'nobody-w4c@mulearn'.");
    let res = t.json("DELETE", &path(&team.user(1).muid), Some(&tok), &json!({})).await;
    coded(&res, 404, "No mentor profile found for this user.");
    profile(&t.pool, team.user(1), true).await;
    let res = t.json("DELETE", &path(&team.user(1).muid), Some(&tok), &json!({})).await;
    coded(&res, 404, "No active mentor grants found to revoke.");
    let res = t.json("DELETE", &path(&team.user(0).muid), Some(&tok), &json!({})).await;
    assert_eq!(res.ok(), &json!({}));
    assert_eq!(res.general(), Some("Mentor assignment revoked successfully."));
    assert_eq!(app_state(&t.pool, &ig_app).await, ("GRANT_REVOKED".to_owned(), None));
    assert_eq!(fraction(&t.pool, "mentor_application", "updated_at", &ig_app).await, Some(0), "whole seconds");
    assert_eq!(grants(&t.pool, &ig_app).await, [("IG_MENTOR".to_owned(), Some(g.clone()), false)]);
    assert!(!holds_mentor_role(&t.pool, team.id(0)).await, "no approval is left");
    assert_eq!(ig_links(&t.pool, team.id(0)).await, [(g, false)]);
    let remarks = format!("IG_MENTOR application {ig_app} was revoked.");
    assert_eq!(actions(&t.pool, team.id(0)).await, [("MENTOR_REVOKE".to_owned(), ig_app, Some(remarks))]);
    t.upstream.wait_for_hook(&role_sync(team.id(0))).await;
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn deactivation_hides_the_mentor_until_reactivated() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "adv", 2).await;
    let tok = token(&admin(&t.pool).await);
    let (g, _) = ig(&t.pool, 5).await;
    let (app, _) = mentor(&t.pool, team.user(0), "IG_MENTOR", &g, None).await;
    let id = profile(&t.pool, team.user(0), true).await;
    let deactivate = format!("{M}/admin/deactivate/{id}/");
    let res = t.json("POST", &deactivate, Some(&tok), &json!({})).await;
    fields(&res, json!({"reason": ["This field is required."]}));
    let res = t.json("POST", &deactivate, Some(&tok), &json!({"reason": "Spam"})).await;
    assert_eq!(res.general(), Some("Mentor deactivated successfully."), "{}", res.json);
    let active: bool = sqlx::query_scalar("SELECT is_active = 1 FROM user_mentor WHERE id = ?")
        .bind(&id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(!active);
    assert_eq!(grants(&t.pool, &app).await, [("IG_MENTOR".to_owned(), Some(g.clone()), true)], "grants stay");
    assert!(holds_mentor_role(&t.pool, team.id(0)).await);
    let text = "Your mentor account has been temporarily deactivated by an administrator. Reason: Spam";
    assert_eq!(
        notes(&t.pool, team.id(0)).await,
        [("Your Mentor Account has been Deactivated".to_owned(), text.to_owned())]
    );
    t.json("POST", &deactivate, Some(&tok), &json!({"reason": "Again"}))
        .await
        .assert_bad("Mentor is already deactivated.");
    let res = t.get(&format!("{M}/admin/deactivated/?search={}", team.mark), Some(&tok)).await;
    let listed: Vec<_> = res.ok()["data"].as_array().unwrap().iter().map(|m| m["id"].clone()).collect();
    assert_eq!(listed, [json!(id)]);
    // Hidden from everyone else (Q5), refused the mentor persona.
    let viewer = Some(team.tok(1));
    let res = t.get(&format!("{M}/public/profile/{id}/"), viewer).await;
    coded(&res, 404, "Mentor profile not found.");
    let res = t.get(&format!("{M}/public/availability/{id}/"), viewer).await;
    coded(&res, 404, "Mentor profile not found.");
    let res = t.json("POST", &format!("{M}/persona/switch/"), Some(team.tok(0)), &json!({"persona": "mentor"})).await;
    coded(&res, 403, "Your mentor account is deactivated. You cannot switch to a mentor persona.");
    let res = t.get(&format!("{M}/persona/current/"), Some(team.tok(0))).await;
    assert_eq!(res.ok()["available_scopes"], json!([]));
    let reactivate = format!("{M}/admin/reactivate/{id}/");
    let res = t.json("POST", &reactivate, Some(&tok), &json!({})).await;
    assert_eq!(res.general(), Some("Mentor reactivated successfully."), "{}", res.json);
    t.json("POST", &reactivate, Some(&tok), &json!({})).await.assert_bad("Mentor is already active.");
    t.get(&format!("{M}/public/profile/{id}/"), viewer).await.ok();
    let kinds: Vec<_> = actions(&t.pool, team.id(0)).await.into_iter().map(|(a, e, _)| (a, e)).collect();
    assert_eq!(kinds, [("MENTOR_DEACTIVATE".to_owned(), id.clone()), ("MENTOR_REACTIVATE".to_owned(), id)]);
    let res = t
        .json("POST", &format!("{M}/admin/reactivate/00000000-0000-0000-0000-000000000000/"), Some(&tok), &json!({}))
        .await;
    coded(&res, 404, "Mentor profile not found.");
    let res = t.json("POST", &deactivate, Some(team.tok(1)), &json!({"reason": "x"})).await;
    assert_failure(&res, axum::http::StatusCode::FORBIDDEN, platform::permission::ROLE_REQUIRED_MESSAGE);
    team.drop(&t.pool).await;
}
