//! `change-company/` and `{id}/preferred-igs/`: an approved mentor asks
//! for a new affiliation or new groups; each request is a new PENDING
//! application for the tier's decider, approved later through verify (Q3
//! supersede).

use serde_json::json;

use super::{M, Team, actions, app_state, apps_of, ig, mentor, notes};
use crate::common::{TestApp, adding_accounts, admin, token};
use crate::companies::{coded, fields};

#[tokio::test]
async fn a_company_mentor_asks_to_move_to_another_company() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "chc", 3).await;
    let (_, old_org) = team.company(&t.pool, 0, "verified", "old").await;
    let (_, new_org) = team.company(&t.pool, 1, "verified", "new").await;
    let (g, _) = ig(&t.pool, 10).await;
    let (old, _) = mentor(&t.pool, team.user(2), "COMPANY_MENTOR", &old_org, Some(true)).await;
    sqlx::query("UPDATE mentor_application SET preferred_ig_ids = JSON_ARRAY(?) WHERE id = ?")
        .bind(&g)
        .bind(&old)
        .execute(&t.pool)
        .await
        .unwrap();
    let path = format!("{M}/change-company/");
    let tok = Some(team.tok(2));
    t.json("POST", &path, tok, &json!({})).await.assert_bad("Organization ID is required.");
    coded(&t.json("POST", &path, tok, &json!({"org_id": "nope"})).await, 404, "Invalid Organization ID.");
    let college = team.org(&t.pool, "College", "campus").await;
    t.json("POST", &path, tok, &json!({"org_id": college}))
        .await
        .assert_bad("A valid company organization is required.");
    let res = t.json("POST", &path, tok, &json!({"org_id": new_org, "reason": "New job"})).await;
    let title = format!("{} new", team.mark);
    let text = format!("Request to change affiliation to {title} submitted successfully. It is pending approval.");
    assert_eq!(res.general(), Some(text.as_str()), "{}", res.json);
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(res.ok()["preferred_ig_ids"], json!([g]), "active groups are carried");
    assert_eq!(app_state(&t.pool, &id).await, ("PENDING".to_owned(), None));
    let owner_notes = notes(&t.pool, team.id(1)).await;
    assert_eq!(
        owner_notes,
        [(
            "New Mentor Application".to_owned(),
            format!("{} has applied to be a mentor for your company.", team.name(2))
        )]
    );
    let remarks = format!(
        "Mentor {} requested to change affiliation from {} old to {title} (pending approval).",
        team.name(2),
        team.mark
    );
    assert!(actions(&t.pool, team.id(2)).await.contains(&(
        "MENTOR_APP_SUBMITTED".to_owned(),
        id.clone(),
        Some(remarks)
    )));
    t.json("POST", &path, tok, &json!({"org_id": new_org}))
        .await
        .assert_bad("You already have an active or pending application for this organization.");
    // The new company's owner approves; the old affiliation is superseded.
    t.json("PATCH", &format!("{M}/verify/{id}/"), Some(team.tok(1)), &json!({"status": "APPROVED"})).await.ok();
    assert_eq!(app_state(&t.pool, &old).await.0, "GRANT_REVOKED");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn only_an_approved_company_mentor_may_ask_and_groups_change_by_request() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "chi", 2).await;
    let ((a, _), (b, _)) = (ig(&t.pool, 10).await, ig(&t.pool, 11).await);
    let (app, _) = mentor(&t.pool, team.user(0), "IG_MENTOR", &a, Some(true)).await;
    let org = team.org(&t.pool, "Company", "firm").await;
    let tok = Some(team.tok(0));
    let res = t.json("POST", &format!("{M}/change-company/"), tok, &json!({"org_id": org})).await;
    res.assert_bad("Only company mentors can change their company affiliation.");
    super::role(&t.pool, team.user(1), "Mentor").await;
    let res = t.json("POST", &format!("{M}/change-company/"), Some(team.tok(1)), &json!({"org_id": org})).await;
    coded(&res, 403, "You must have an approved mentor application to change your affiliation.");
    let path = format!("{M}/{app}/preferred-igs/");
    let res = t.get(&path, tok).await;
    assert_eq!((&res.ok()["id"], &res.ok()["preferred_ig_ids"]), (&json!(app), &json!([a])));
    let missing = format!("{M}/00000000-0000-0000-0000-000000000000/preferred-igs/");
    coded(&t.get(&missing, tok).await, 404, "No approved mentor application found with this ID for your account.");
    fields(&t.json("PATCH", &path, tok, &json!({})).await, json!({"preferred_ig_ids": ["This field is required."]}));
    t.json("PATCH", &path, tok, &json!({"preferred_ig_ids": [a]}))
        .await
        .assert_bad("No change — these are already the active Interest Groups for this application.");
    let res = t.json("PATCH", &path, tok, &json!({"preferred_ig_ids": [a, b]})).await;
    assert_eq!(res.general(), Some("Interest Group change request submitted successfully. It is pending approval."));
    let new = res.ok()["id"].as_str().unwrap().to_owned();
    let reason = format!("Interest Group preference change requested (supersedes application {app}).");
    assert_eq!(res.ok()["reason"], json!(reason));
    let told: Vec<_> =
        notes(&t.pool, &admin(&t.pool).await.id).await.into_iter().filter(|(_, d)| d.contains(&team.mark)).collect();
    let text = format!("{} has requested to change their Interest Groups.", team.name(0));
    assert_eq!(told, [("IG Mentor Preference Change Request".to_owned(), text)]);
    t.json("PATCH", &path, tok, &json!({"preferred_ig_ids": [b]}))
        .await
        .assert_bad("You already have a pending change request for this mentor tier.");
    // An Admin approves the request: the old application is replaced.
    let tok_admin = token(&admin(&t.pool).await);
    t.json("PATCH", &format!("{M}/verify/{new}/"), Some(&tok_admin), &json!({"status": "APPROVED"})).await.ok();
    let states: Vec<_> = apps_of(&t.pool, team.id(0)).await.into_iter().map(|(id, s, _)| (id, s)).collect();
    assert!(states.contains(&(app.clone(), "GRANT_REVOKED".to_owned())), "{states:?}");
    assert!(states.contains(&(new, "APPROVED".to_owned())), "{states:?}");
    team.drop(&t.pool).await;
}
