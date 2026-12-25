//! `PATCH verify/{id}/` for every tier: who may decide (W4-MEN-3, the
//! company's managers through `companies::actor`), what an approval
//! writes row by row (Q2), the job-conflict guard, the supersede of the
//! tier's older approval (Q3), a campus grant without a College link (Q4),
//! the group cap, and the finality of a revoked application (W4-MEN-2).

use mentors::review::verify::{JOB_CONFLICT, NOT_ALLOWED, NOTE_REQUIRED, OWN, REVOKED};
use serde_json::json;

use super::{
    M, Team, actions, app_state, application, grants, holds_mentor_role, ig, ig_links, mentor, notes, org_links, role,
    role_sync, typed,
};
use crate::common::{TestApp, adding_accounts, admin, fraction, token};
use crate::companies::{coded, fields, link};

fn approve() -> serde_json::Value {
    json!({"status": "APPROVED"})
}

#[tokio::test]
async fn only_a_lead_of_every_group_approves_and_the_grant_is_written_row_by_row() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "vig", 4).await;
    let ((a, a_code), (b, b_code)) = (ig(&t.pool, 3).await, ig(&t.pool, 4).await);
    let applicant = team.user(0);
    let id = application(&t.pool, applicant, applicant, "IG_MENTOR", "PENDING", None, &[&a, &b]).await;
    role(&t.pool, team.user(1), &format!("{a_code} IGLead")).await;
    role(&t.pool, team.user(2), &format!("{a_code} IGLead")).await;
    crate::common::grant(&t.pool, team.user(2), &format!("{b_code} IGLead"), false, true).await;
    role(&t.pool, team.user(3), &format!("{a_code} IGLead")).await;
    role(&t.pool, team.user(3), &format!("{b_code} IGLead")).await;
    let path = format!("{M}/verify/{id}/");
    for i in [1, 2] {
        coded(&t.json("PATCH", &path, Some(team.tok(i)), &approve()).await, 403, NOT_ALLOWED);
    }
    coded(&t.json("PATCH", &path, Some(team.tok(0)), &approve()).await, 403, OWN);
    let res = t.json("PATCH", &path, Some(team.tok(3)), &approve()).await;
    assert_eq!(res.general(), Some("Mentor status updated to APPROVED successfully."), "{}", res.json);
    assert_eq!(app_state(&t.pool, &id).await, ("APPROVED".to_owned(), None));
    for stamp in ["verified_at", "updated_at"] {
        assert_eq!(fraction(&t.pool, "mentor_application", stamp, &id).await, Some(0), "{stamp}: whole seconds");
    }
    let verified_by: Option<String> = sqlx::query_scalar("SELECT verified_by_id FROM mentor_application WHERE id = ?")
        .bind(&id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(verified_by.as_deref(), Some(team.id(3)));
    let mut both = [a.clone(), b.clone()];
    both.sort();
    let want: Vec<_> = both.iter().map(|g| ("IG_MENTOR".to_owned(), Some(g.clone()), true)).collect();
    assert_eq!(grants(&t.pool, &id).await, want);
    assert!(holds_mentor_role(&t.pool, team.id(0)).await);
    assert_eq!(ig_links(&t.pool, team.id(0)).await, both.iter().map(|g| (g.clone(), true)).collect::<Vec<_>>());
    assert_eq!(org_links(&t.pool, team.id(0)).await, []);
    let remarks = format!("IG_MENTOR application for {} was approved by {}.", team.name(0), team.name(3));
    assert_eq!(actions(&t.pool, team.id(0)).await, [("MENTOR_VERIFY".to_owned(), id.clone(), Some(remarks))]);
    let told: Vec<_> =
        notes(&t.pool, &admin(&t.pool).await.id).await.into_iter().filter(|(_, d)| d.contains(&team.mark)).collect();
    let text = format!("{} approved the IG mentor application for {}.", team.name(3), team.name(0));
    assert_eq!(told, [("IG Mentor Application Approved".to_owned(), text)]);
    let profiles: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_mentor WHERE user_id = ? AND is_active = 1")
        .bind(team.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(profiles, 1, "the approval makes the profile");
    t.upstream.wait_for_hook(&role_sync(team.id(0))).await;
    let res = t.json("PATCH", &path, Some(team.tok(3)), &approve()).await;
    res.assert_bad(&format!("This mentor application has already been approved by {}.", team.name(3)));
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn an_admin_rejection_needs_a_note_and_a_revoked_application_is_final() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "vrj", 1).await;
    let boss = admin(&t.pool).await;
    let tok = token(&boss);
    let me = team.user(0);
    let (a, _) = ig(&t.pool, 3).await;
    let missing = format!("{M}/verify/00000000-0000-0000-0000-000000000000/");
    coded(&t.json("PATCH", &missing, Some(&tok), &approve()).await, 404, "Mentor application not found.");
    let id = application(&t.pool, me, me, "CAMPUS_MENTOR", "PENDING", None, &[]).await;
    let path = format!("{M}/verify/{id}/");
    fields(
        &t.json("PATCH", &path, Some(&tok), &json!({"status": "REJECTED"})).await,
        json!({"non_field_errors": [NOTE_REQUIRED]}),
    );
    let res = t.json("PATCH", &path, Some(&tok), &json!({"status": "MAYBE"})).await;
    fields(&res, json!({"status": ["\"MAYBE\" is not a valid choice."]}));
    let res = t.json("PATCH", &path, Some(&tok), &json!({"status": "REJECTED", "verification_note": "Not yet"})).await;
    assert_eq!(res.general(), Some("Mentor status updated to REJECTED successfully."), "{}", res.json);
    assert_eq!(app_state(&t.pool, &id).await, ("REJECTED".to_owned(), Some("Not yet".to_owned())));
    assert_eq!(fraction(&t.pool, "mentor_application", "updated_at", &id).await, Some(0), "whole seconds");
    assert_eq!(grants(&t.pool, &id).await, []);
    assert!(!holds_mentor_role(&t.pool, team.id(0)).await);
    let boss_name: String = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(&boss.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let res = t.json("PATCH", &path, Some(&tok), &approve()).await;
    res.assert_bad(&format!("This mentor application has already been rejected by {boss_name}."));
    let revoked = application(&t.pool, me, me, "IG_MENTOR", "GRANT_REVOKED", None, &[&a]).await;
    t.json("PATCH", &format!("{M}/verify/{revoked}/"), Some(&tok), &approve()).await.assert_bad(REVOKED);
    assert_eq!(app_state(&t.pool, &revoked).await.0, "GRANT_REVOKED");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_companys_managers_decide_its_mentors_unless_a_job_is_open() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "vco", 5).await;
    let (company, org) = team.company(&t.pool, 0, "verified", "co").await;
    link(&t.pool, &company, team.user(1), team.user(0), "Accepted").await;
    link(&t.pool, &company, team.user(2), team.user(0), "Pending").await;
    let first = application(&t.pool, team.user(3), team.user(3), "COMPANY_MENTOR", "PENDING", Some(&org), &[]).await;
    sqlx::query("UPDATE mentor_application SET preferred_ig_ids = JSON_ARRAY() WHERE id = ?")
        .bind(&first)
        .execute(&t.pool)
        .await
        .unwrap();
    let path = format!("{M}/verify/{first}/");
    coded(&t.json("PATCH", &path, Some(team.tok(2)), &approve()).await, 403, NOT_ALLOWED);
    let admin_tok = token(&admin(&t.pool).await);
    coded(&t.json("PATCH", &path, Some(&admin_tok), &approve()).await, 403, NOT_ALLOWED);
    t.json("PATCH", &path, Some(team.tok(1)), &approve()).await.ok();
    assert_eq!(grants(&t.pool, &first).await, [("COMPANY_MENTOR".to_owned(), Some(org.clone()), true)]);
    // The stored `[]` stays `[]`, as Django's verify never assigns the list.
    let detail = t.get(&format!("{M}/detail/{first}/"), Some(&admin_tok)).await;
    assert_eq!(detail.ok()["preferred_ig_ids"], json!([]), "{}", detail.json);
    assert!(holds_mentor_role(&t.pool, team.id(3)).await);
    assert_eq!(org_links(&t.pool, team.id(3)).await, [(org.clone(), true)]);
    assert_eq!(typed(&t.pool, team.id(3)).await, [("COMPANY_MENTOR_APPLICATION_APPROVED".to_owned(), Some(first))]);
    let told: Vec<_> =
        notes(&t.pool, &admin(&t.pool).await.id).await.into_iter().filter(|(_, d)| d.contains(&team.mark)).collect();
    let text = format!("{} approved the company-mentor application for {}.", team.name(1), team.name(3));
    assert_eq!(told, [("Company Mentor Approved".to_owned(), text)]);
    // An open job application to the company blocks the grant.
    let job = crate::companies::job(&t.pool, &company, team.user(0), "Active", &team.mark).await;
    crate::companies::application(&t.pool, &job, team.user(4), "Pending").await;
    let second = application(&t.pool, team.user(4), team.user(4), "COMPANY_MENTOR", "PENDING", Some(&org), &[]).await;
    let res = t.json("PATCH", &format!("{M}/verify/{second}/"), Some(team.tok(0)), &approve()).await;
    res.assert_bad(JOB_CONFLICT);
    assert_eq!(app_state(&t.pool, &second).await.0, "PENDING");
    assert!(!holds_mentor_role(&t.pool, team.id(4)).await);
    sqlx::query("DELETE FROM user_job_application WHERE job_id = ?").bind(&job).execute(&t.pool).await.unwrap();
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn an_approval_supersedes_the_tiers_older_one_and_campus_gets_no_college_link() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "vsp", 2).await;
    let tok = token(&admin(&t.pool).await);
    let (old_org, new_org) = (team.org(&t.pool, "Company", "o1").await, team.org(&t.pool, "Company", "o2").await);
    let (old, old_grant) = mentor(&t.pool, team.user(1), "COMPANY_MENTOR", &old_org, Some(true)).await;
    let new = application(&t.pool, team.user(1), team.user(1), "COMPANY_MENTOR", "PENDING", Some(&new_org), &[]).await;
    t.json("PATCH", &format!("{M}/verify/{new}/"), Some(&tok), &approve()).await.ok();
    let today = chrono::Utc::now().format("%Y-%m-%d");
    let note = format!("Affiliation changed and this application was superseded on {today}. Replaced by {new}.");
    assert_eq!(app_state(&t.pool, &old).await, ("GRANT_REVOKED".to_owned(), Some(note)));
    assert_eq!(grants(&t.pool, &old).await, [("COMPANY_MENTOR".to_owned(), Some(old_org), false)]);
    let revoked_by: Option<String> = sqlx::query_scalar("SELECT revoked_by FROM mentor_scope_grant WHERE id = ?")
        .bind(&old_grant)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(revoked_by, Some(admin(&t.pool).await.id));
    assert_eq!(grants(&t.pool, &new).await, [("COMPANY_MENTOR".to_owned(), Some(new_org.clone()), true)]);
    assert!(holds_mentor_role(&t.pool, team.id(1)).await, "the new approval keeps the role");
    let kinds: Vec<_> = actions(&t.pool, team.id(1)).await.into_iter().map(|(a, e, _)| (a, e)).collect();
    assert!(kinds.contains(&("MENTOR_REVOKE".to_owned(), old.clone())), "{kinds:?}");
    assert!(kinds.contains(&("MENTOR_VERIFY".to_owned(), new.clone())), "{kinds:?}");
    t.json("PATCH", &format!("{M}/verify/{old}/"), Some(&tok), &approve()).await.assert_bad(REVOKED);
    // A campus grant comes from the grant alone (Q4).
    let college = team.org(&t.pool, "College", "campus").await;
    let campus =
        application(&t.pool, team.user(1), team.user(1), "CAMPUS_MENTOR", "PENDING", Some(&college), &[]).await;
    t.json("PATCH", &format!("{M}/verify/{campus}/"), Some(&tok), &approve()).await.ok();
    assert_eq!(grants(&t.pool, &campus).await, [("CAMPUS_MENTOR".to_owned(), Some(college.clone()), true)]);
    assert_eq!(org_links(&t.pool, team.id(1)).await, [(new_org, true)], "no College link");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn an_approval_past_five_groups_is_refused() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "vcp", 1).await;
    let me = team.user(0);
    let mut held = Vec::new();
    for i in 0..5 {
        held.push(ig(&t.pool, i).await.0);
    }
    let refs: Vec<&str> = held.iter().map(String::as_str).collect();
    let tok = token(&admin(&t.pool).await);
    // Groups count across tiers: a company mentorship already holds five.
    let org = team.org(&t.pool, "Company", "cap").await;
    let first = application(&t.pool, me, me, "COMPANY_MENTOR", "PENDING", Some(&org), &refs).await;
    t.json("PATCH", &format!("{M}/verify/{first}/"), Some(&tok), &approve()).await.ok();
    assert_eq!(ig_links(&t.pool, team.id(0)).await.len(), 5);
    let (sixth, _) = ig(&t.pool, 5).await;
    let more = application(&t.pool, me, me, "IG_MENTOR", "PENDING", None, &[&sixth]).await;
    let res = t.json("PATCH", &format!("{M}/verify/{more}/"), Some(&tok), &approve()).await;
    let text = mentors::model::over_cap("Approving this application would give the mentor", 6);
    fields(&res, json!({"non_field_errors": [text]}));
    assert_eq!(app_state(&t.pool, &more).await.0, "PENDING");
    team.drop(&t.pool).await;
}
