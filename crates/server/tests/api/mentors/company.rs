//! `dashboard/company/mentor/` `nominate/`, `apply/` and `list/` (W4-COM
//! #21-#23): the company's managers nominate a member (approved at once
//! through the one grant helper, Q2) and read the applications; anyone else
//! applies to a verified company (about and reason fit their columns,
//! W4-MEN-35); the owner hears of it once (W4-COM-37).

use serde_json::json;

use super::{CM, Team, actions, application, grants, holds_mentor_role, notes, org_links, role_sync, typed};
use crate::common::{TestApp, adding_accounts};
use crate::companies::{coded, fields, link};

#[tokio::test]
async fn a_manager_nominates_a_member_who_is_approved_at_once() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "cnm", 4).await;
    let (company, org) = team.company(&t.pool, 0, "verified", "co").await;
    link(&t.pool, &company, team.user(1), team.user(0), "Accepted").await;
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
         VALUES (UUID(), ?, ?, 0, ?, UTC_TIMESTAMP())",
    )
    .bind(team.id(2))
    .bind(&org)
    .bind(team.id(2))
    .execute(&t.pool)
    .await
    .unwrap();
    let path = format!("{CM}/nominate/");
    let target = team.user(2).muid.clone();
    let sent = json!({"muid": target, "reason": "Our senior engineer"});
    let res = t.json("POST", &path, Some(team.tok(3)), &sent).await;
    coded(&res, 403, "You must be the company owner or an accepted co-admin to nominate mentors.");
    fields(&t.json("POST", &path, Some(team.tok(1)), &json!({})).await, json!({"muid": ["This field is required."]}));
    let res = t.json("POST", &path, Some(team.tok(1)), &json!({"muid": team.user(1).muid})).await;
    fields(&res, json!({"muid": ["You cannot nominate yourself as your company's mentor."]}));
    let res = t.json("POST", &path, Some(team.tok(1)), &json!({"muid": team.user(3).muid})).await;
    fields(
        &res,
        json!({"muid": [format!("User '{}' is not a member of this company's organisation.", team.user(3).muid)]}),
    );
    // An old unverified, inactive Mentor link is repaired (W4-MEN-5).
    crate::common::grant(&t.pool, team.user(2), "Mentor", false, false).await;
    let res = t.json("POST", &path, Some(team.tok(1)), &sent).await;
    assert_eq!(res.general(), Some("User approved as Company Mentor successfully."), "{}", res.json);
    let row = res.ok().clone();
    let id = row["id"].as_str().unwrap().to_owned();
    assert_eq!(
        row,
        json!({"id": id, "user_id": team.id(2), "user_name": team.name(2), "user_email": row["user_email"],
               "org_name": format!("{} co", team.mark), "mentor_tier": "COMPANY_MENTOR", "status": "APPROVED",
               "reason": "Our senior engineer", "verification_note": null, "verified_at": row["verified_at"]})
    );
    assert_eq!(grants(&t.pool, &id).await, [("COMPANY_MENTOR".to_owned(), Some(org.clone()), true)]);
    assert!(holds_mentor_role(&t.pool, team.id(2)).await);
    let igs: Option<String> =
        sqlx::query_scalar("SELECT CAST(preferred_ig_ids AS CHAR) FROM mentor_application WHERE id = ?")
            .bind(&id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(igs, None, "Django's nomination stores no list");
    assert_eq!(org_links(&t.pool, team.id(2)).await, [(org.clone(), true)], "the membership is verified");
    assert_eq!(typed(&t.pool, team.id(2)).await, [("MENTOR_NOMINATED".to_owned(), Some(id.clone()))]);
    let remarks =
        format!("Company owner {} directly nominated {} as a mentor for {} co.", team.name(1), team.name(2), team.mark);
    assert_eq!(actions(&t.pool, team.id(2)).await, [("MENTOR_VERIFY".to_owned(), id.clone(), Some(remarks))]);
    t.upstream.wait_for_hook(&role_sync(team.id(2))).await;
    let res = t.json("POST", &path, Some(team.tok(0)), &sent).await;
    fields(
        &res,
        json!({"non_field_errors": ["This user already has a approved Company Mentor application for your company."]}),
    );
    let res = t.get(&format!("{CM}/list/"), Some(team.tok(0))).await;
    let ids: Vec<_> = res.ok().as_array().unwrap().iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, [json!(id)]);
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn anyone_else_applies_to_a_verified_company() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "cap", 3).await;
    let (company, org) = team.company(&t.pool, 0, "verified", "co").await;
    let (pending, _) = team.company(&t.pool, 0, "pending", "draft").await;
    link(&t.pool, &company, team.user(1), team.user(0), "Accepted").await;
    let path = format!("{CM}/apply/");
    let res = t.json("POST", &path, Some(team.tok(2)), &json!({"company_id": pending})).await;
    fields(&res, json!({"company_id": ["No verified company found with this ID."]}));
    let res = t.json("POST", &path, Some(team.tok(0)), &json!({"company_id": company})).await;
    fields(&res, json!({"non_field_errors": ["You cannot apply to be a mentor for your own company."]}));
    let res = t.json("POST", &path, Some(team.tok(1)), &json!({"company_id": company})).await;
    fields(&res, json!({"company_id": ["You cannot apply to be a mentor for a company you own or co-administer."]}));
    let res =
        t.json("POST", &path, Some(team.tok(2)), &json!({"company_id": company, "reason": "x".repeat(1001)})).await;
    fields(&res, json!({"reason": ["Ensure this field has no more than 1000 characters."]}));
    let sent = json!({"company_id": company, "reason": "I know the stack", "about": "Engineer"});
    let res = t.json("POST", &path, Some(team.tok(2)), &sent).await;
    assert_eq!(res.general(), Some("Application submitted successfully. It is pending review by the company owner."));
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(res.ok()["status"], "PENDING");
    assert_eq!(grants(&t.pool, &id).await, []);
    assert!(!holds_mentor_role(&t.pool, team.id(2)).await);
    // One notice, the typed one: Django's legacy notice was never written (W4-COM-37).
    let typed_text = format!("{} has applied to be a mentor for {} co.", team.name(2), team.mark);
    assert_eq!(notes(&t.pool, team.id(0)).await, [("New Mentor Application".to_owned(), typed_text)]);
    assert_eq!(
        typed(&t.pool, team.id(0)).await,
        [("COMPANY_MENTOR_APPLICATION_SUBMITTED".to_owned(), Some(id.clone()))]
    );
    let res = t.json("POST", &path, Some(team.tok(2)), &sent).await;
    fields(
        &res,
        json!({"non_field_errors": ["You already have a pending Company Mentor application for this company."]}),
    );
    // A rejected one does not block a new one.
    sqlx::query("UPDATE mentor_application SET status = 'REJECTED' WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    t.json("POST", &path, Some(team.tok(2)), &sent).await.ok();
    let other = application(&t.pool, team.user(2), team.user(2), "IG_MENTOR", "PENDING", Some(&org), &[]).await;
    let res = t.get(&format!("{CM}/list/?company_id={company}"), Some(team.tok(1))).await;
    assert_eq!(res.ok().as_array().unwrap().len(), 2);
    let listed: Vec<_> = res.ok().as_array().unwrap().iter().map(|r| r["id"].clone()).collect();
    assert!(!listed.contains(&json!(other)), "company mentor applications only");
    team.drop(&t.pool).await;
}
