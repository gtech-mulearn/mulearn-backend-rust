//! `register/` (POST, GET, PATCH) and `status/`: a new application waits
//! with its profile, LinkedIn and notices; the serializer's refusals write
//! nothing; a PENDING application is edited, a REJECTED one resubmitted,
//! an approved or revoked one refused (Q3).

use mentors::form::{LINKEDIN, NO_IGS};
use mentors::model::CAMPUS_SELF_SERVICE;
use serde_json::json;

use super::{M, Team, actions, application, apps_of, ig, notes};
use crate::common::{TestApp, adding_accounts, admin, fraction, token};
use crate::companies::{coded, fields};

#[tokio::test]
async fn an_ig_application_waits_with_its_profile_and_notices() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "mrg", 3).await;
    let ((a, a_code), (b, _)) = (ig(&t.pool, 1).await, ig(&t.pool, 2).await);
    // Leads hear of it through held links only (W4-MEN-32).
    crate::common::grant(&t.pool, team.user(1), &format!("{a_code} IGLead"), true, true).await;
    crate::common::grant(&t.pool, team.user(2), &format!("{a_code} IGLead"), false, true).await;
    let link = "https://www.linkedin.com/in/w4c-mentor";
    let sent = json!({"mentor_tier": "IG_MENTOR", "preferred_ig_ids": [b, a], "about": "I teach", "hours": "2-5",
                      "reason": "To help", "linkedin": link});
    let res = t.json("POST", &format!("{M}/register/"), Some(team.tok(0)), &sent).await;
    let data = res.ok().clone();
    assert_eq!(res.general(), Some("Mentor registration submitted successfully."));
    let id = data["id"].as_str().unwrap().to_owned();
    assert_eq!(
        data,
        json!({"id": id, "reason": "To help", "preferred_ig_ids": [b, a], "mentor_tier": "IG_MENTOR", "org": null,
               "about": "I teach", "expertise": null, "hours": "2-5"})
    );
    assert_eq!(apps_of(&t.pool, team.id(0)).await, [(id.clone(), "PENDING".to_owned(), None)]);
    for stamp in ["created_at", "updated_at"] {
        assert_eq!(fraction(&t.pool, "mentor_application", stamp, &id).await, Some(0), "{stamp}: whole seconds");
    }
    let stored: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT (SELECT linkedin FROM socials WHERE user_id = ?), (SELECT about FROM user_mentor WHERE user_id = ?)",
    )
    .bind(team.id(0))
    .bind(team.id(0))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(stored, (Some(link.to_owned()), Some("I teach".to_owned())));
    let seen: Vec<_> =
        notes(&t.pool, &admin(&t.pool).await.id).await.into_iter().filter(|(_, d)| d.contains(&team.mark)).collect();
    let text = format!("{} has applied to be a ig mentor.", team.name(0));
    assert_eq!(seen, [("New IG Mentor Application".to_owned(), text)]);
    let titles = |n: Vec<(String, String)>| n.into_iter().map(|(title, _)| title).collect::<Vec<_>>();
    assert_eq!(titles(notes(&t.pool, team.id(1)).await), ["New IG Mentor Application"]);
    let button: Option<String> = sqlx::query_scalar("SELECT button FROM notification WHERE user_id = ?")
        .bind(team.id(1))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(button.as_deref(), Some("View Appli"), "cut to the column, the notice written (W4-MEN-36)");
    assert_eq!(titles(notes(&t.pool, team.id(2)).await), Vec::<String>::new(), "an unverified lead hears nothing");
    // One open IG application at a time.
    let res = t.json("POST", &format!("{M}/register/"), Some(team.tok(0)), &sent).await;
    res.assert_bad("You already have an active or pending IG mentor application.");
    let res = t.get(&format!("{M}/register/"), Some(team.tok(0))).await;
    let own = res.ok();
    assert_eq!(own["status"], "PENDING");
    assert_eq!(own["editable"], true);
    assert_eq!(own["rejection_reason"], json!(null));
    assert_eq!(own["linkedin"], link);
    let mut groups = [a.clone(), b.clone()];
    groups.sort();
    let want: Vec<_> = groups.iter().map(|g| json!({"id": g, "status": "active"})).collect();
    assert_eq!(own["preferred_igs"], json!(want));
    let res = t.get(&format!("{M}/status/"), Some(team.tok(0))).await;
    let list = res.ok().clone();
    assert_eq!(res.general(), Some("Successfully retrieved all mentor application statuses."));
    assert_eq!(list.as_array().unwrap().len(), 1);
    let item = &list[0];
    assert_eq!(
        (&item["id"], &item["status"], &item["organization"], &item["verified_by"]),
        (&json!(id), &json!("PENDING"), &json!(null), &json!(null))
    );
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_serializers_refusals_write_nothing() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "rgx", 1).await;
    let tok = Some(team.tok(0));
    let path = format!("{M}/register/");
    let res = t.json("POST", &path, tok, &json!({"mentor_tier": "IG_MENTOR"})).await;
    fields(&res, json!({"preferred_ig_ids": [NO_IGS]}));
    let res = t.json("POST", &path, tok, &json!({"mentor_tier": "IG_MENTOR", "preferred_ig_ids": []})).await;
    fields(&res, json!({"preferred_ig_ids": [NO_IGS]}));
    let res = t.json("POST", &path, tok, &json!({"mentor_tier": "CAMPUS_MENTOR"})).await;
    fields(&res, json!({"mentor_tier": [CAMPUS_SELF_SERVICE]}));
    let mut six = Vec::new();
    for i in 0..6 {
        six.push(ig(&t.pool, i).await.0);
    }
    let res = t.json("POST", &path, tok, &json!({"mentor_tier": "IG_MENTOR", "preferred_ig_ids": six})).await;
    fields(&res, json!({"preferred_ig_ids": ["You can select at most 5 Interest Groups."]}));
    let one = &six[..1];
    let bad_link = json!({"mentor_tier": "IG_MENTOR", "preferred_ig_ids": one, "linkedin": "https://x.com/me"});
    fields(&t.json("POST", &path, tok, &bad_link).await, json!({"linkedin": [LINKEDIN]}));
    let res = t.json("POST", &path, tok, &json!({"mentor_tier": "COMPANY_MENTOR"})).await;
    res.assert_bad("Organization is required for this mentor tier.");
    let script = json!({"mentor_tier": "IG_MENTOR", "preferred_ig_ids": one, "about": "<script>x"});
    fields(&t.json("POST", &path, tok, &script).await, json!({"about": [mentors::form::SCRIPT]}));
    assert_eq!(apps_of(&t.pool, team.id(0)).await, []);
    let none: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM user_mentor WHERE user_id = ?)")
        .bind(team.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(none, "a refused application leaves no profile");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn a_pending_application_is_edited_and_a_rejected_one_resubmitted() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "rge", 2).await;
    let (a, _) = ig(&t.pool, 1).await;
    let me = team.user(0);
    let id = application(&t.pool, me, me, "IG_MENTOR", "PENDING", None, &[&a]).await;
    let path = format!("{M}/register/");
    let tok = Some(team.tok(0));
    t.json("PATCH", &path, tok, &json!({"reason": "x"}))
        .await
        .assert_bad("Mentor application ID ('id') is required for an update.");
    let res = t.json("PATCH", &path, Some(team.tok(1)), &json!({"id": id, "reason": "x"})).await;
    coded(&res, 404, "No mentor registration request found for your account with the given ID.");
    let res = t.json("PATCH", &path, tok, &json!({"id": id, "preferred_ig_ids": []})).await;
    fields(&res, json!({"preferred_ig_ids": ["You must mentor at least one Interest Group."]}));
    let res = t.json("PATCH", &path, tok, &json!({"id": id, "reason": "New reason"})).await;
    assert_eq!(res.ok()["reason"], "New reason");
    assert_eq!(res.general(), Some("Mentor application updated successfully."));
    assert_eq!(fraction(&t.pool, "mentor_application", "updated_at", &id).await, Some(0), "whole seconds");
    // An Admin rejects it; the applicant reads why, then resubmits.
    let admin_tok = token(&admin(&t.pool).await);
    let decide = json!({"status": "REJECTED", "verification_note": "Add your expertise"});
    t.json("PATCH", &format!("{M}/verify/{id}/"), Some(&admin_tok), &decide).await.ok();
    let res = t.get(&format!("{M}/register/"), tok).await;
    assert_eq!(res.ok()["rejection_reason"], "Add your expertise");
    let res = t.json("PATCH", &path, tok, &json!({"id": id, "about": "Rust"})).await;
    assert_eq!(res.ok()["status"], "PENDING");
    assert_eq!(res.general(), Some("Mentor registration updated and resubmitted successfully."));
    assert_eq!(apps_of(&t.pool, team.id(0)).await, [(id.clone(), "PENDING".to_owned(), None)]);
    let approved = application(&t.pool, me, me, "IG_MENTOR", "APPROVED", None, &[&a]).await;
    t.json("PATCH", &path, tok, &json!({"id": approved, "reason": "x"})).await.assert_bad(
        "Your mentor application is already approved. Please use the profile endpoint to update your details.",
    );
    // A revoked application is final (Q3).
    let revoked = application(&t.pool, me, me, "IG_MENTOR", "GRANT_REVOKED", None, &[&a]).await;
    t.json("PATCH", &path, tok, &json!({"id": revoked, "reason": "x"}))
        .await
        .assert_bad("This mentor application can no longer be edited. Please submit a new application.");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn a_company_application_tells_the_owner() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "rgc", 2).await;
    let (_, org) = team.company(&t.pool, 0, "verified", "co").await;
    let sent = json!({"mentor_tier": "COMPANY_MENTOR", "org": org, "about": "Hiring help"});
    let res = t.json("POST", &format!("{M}/register/"), Some(team.tok(1)), &sent).await;
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(res.ok()["org"], json!(org));
    assert_eq!(
        notes(&t.pool, team.id(0)).await,
        [(
            "New Mentor Application".to_owned(),
            format!("{} has applied to be a mentor for your company.", team.name(1))
        )]
    );
    let remarks = format!("New company mentor application from {} for {} co.", team.name(1), team.mark);
    assert_eq!(actions(&t.pool, team.id(1)).await, [("MENTOR_APP_SUBMITTED".to_owned(), id, Some(remarks))]);
    let res = t.json("POST", &format!("{M}/register/"), Some(team.tok(1)), &sent).await;
    res.assert_bad("You already have an active or pending company mentor application for this organization.");
    team.drop(&t.pool).await;
}
