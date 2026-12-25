//! The company and admin sides of problem statements: the role and the
//! caller's own verified company (G-Q10), the row-locked status actions
//! and their 409s, the audit rows, the admin's re-links and their
//! notifications, and the filters matched without regard to case (W4-PRJ-9).

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::{Value, json};

use super::{PS, People, assert_failure, audits, company, drop_statements, interaction, mark, notes, statement};
use crate::common::{TestApp, adding_accounts, admin, grant, token};

/// `items` in a fixed order (rows stamped within one second come back in any).
fn sorted<T: std::fmt::Debug>(mut items: Vec<T>) -> Vec<T> {
    items.sort_by_key(|i| format!("{i:?}"));
    items
}

fn body(title: &str) -> Value {
    json!({"title": title, "description": "Sensors that read water quality.", "category": "IoT",
           "skills": ["Rust", " rust", "Go"], "deadline": "2100-01-01T00:00:00Z"})
}

/// Grants the Company role to the first `n` accounts.
async fn companies(t: &TestApp, p: &People, n: usize) {
    for user in &p.users[..n] {
        grant(&t.pool, user, "Company", true, true).await;
    }
}

#[tokio::test]
async fn a_company_manages_only_its_own_statements() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "psco", 4).await;
    companies(&t, &p, 3).await;
    let m = mark("co");
    let own = company(&t.pool, &p.users[0], "verified", &format!("{m}a")).await;
    let other = company(&t.pool, &p.users[1], "verified", &format!("{m}b")).await;
    company(&t.pool, &p.users[2], "pending", &format!("{m}c")).await;
    let res = t.get(&format!("{PS}/company/"), Some(p.tok(3))).await;
    assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    let res = t.get(&format!("{PS}/company/"), Some(p.tok(2))).await;
    assert_failure(&res, StatusCode::FORBIDDEN, "Verified company profile not found or access denied.");
    let res = t.json("POST", &format!("{PS}/company/"), Some(p.tok(0)), &json!({"muid": "x", "title": "y"})).await;
    assert_eq!(res.json["message"], json!({"general": [], "muid": ["Unknown field."]}));
    let res = t.json("POST", &format!("{PS}/company/"), Some(p.tok(0)), &body(&format!("{m} water"))).await;
    assert_eq!(res.general(), Some("Problem statement created."));
    let made = res.ok().clone();
    let id = made["id"].as_str().unwrap().to_owned();
    assert_eq!(made["status"], "Draft");
    assert_eq!(made["skills"], json!(["Rust", "Go"]));
    assert_eq!(made["company"], json!({"id": own, "name": format!("{m}a"), "logo": null}));
    assert_eq!(made["creator"], json!({"type": "company", "id": own, "name": format!("{m}a"), "logo": null}));
    assert_eq!(
        (made["created_by"].as_str(), made["on_behalf_of"].clone()),
        (Some(p.users[0].id.as_str()), Value::Null)
    );
    assert_eq!(made["interaction_counts"], json!({"Trying": 0, "Submitted": 0}));
    let theirs = statement(&t.pool, &p.users[1], Some(&other), "Draft", None, &format!("{m} theirs")).await;
    for (method, path) in [
        ("GET", format!("{PS}/company/{theirs}/")),
        ("PATCH", format!("{PS}/company/{theirs}/")),
        ("DELETE", format!("{PS}/company/{theirs}/")),
        ("POST", format!("{PS}/company/{theirs}/publish/")),
        ("GET", format!("{PS}/company/{theirs}/interactions/")),
    ] {
        assert_failure(
            &t.json(method, &path, Some(p.tok(0)), &json!({})).await,
            StatusCode::NOT_FOUND,
            "Problem statement not found.",
        );
    }
    for (query, count) in [("", 1), ("?source=Company", 1), ("?source=MULEARN", 0), ("?status=draft", 1)] {
        let res = t.get(&format!("{PS}/company/{query}"), Some(p.tok(0))).await;
        assert_eq!(res.ok()["pagination"]["count"], count, "{query}: {}", res.json);
    }
    let one = format!("{PS}/company/{id}/");
    assert_eq!(t.get(&one, Some(p.tok(0))).await.ok(), &made);
    let res = t.json("PATCH", &one, Some(p.tok(0)), &json!({"title": format!("{m} edited")})).await;
    assert_eq!(res.general(), Some("Problem statement updated."));
    assert_eq!(res.ok()["title"], format!("{m} edited"));
    drop_statements(&t.pool, &[id, theirs]).await;
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn the_status_actions_refuse_repeats_and_are_audited_and_a_delete_takes_the_interactions() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "psst", 2).await;
    companies(&t, &p, 1).await;
    let m = mark("st");
    let own = company(&t.pool, &p.users[0], "verified", &format!("{m}a")).await;
    let id = statement(&t.pool, &p.users[0], Some(&own), "Draft", Some(48), &format!("{m} water")).await;
    let one = format!("{PS}/company/{id}/");
    let res = t.json("POST", &format!("{one}publish/"), Some(p.tok(0)), &json!({})).await;
    assert_eq!(res.general(), Some("Problem statement published."));
    assert_eq!(
        (res.ok()["status"].as_str(), res.ok()["published_by"].as_str()),
        (Some("Published"), Some(p.users[0].id.as_str()))
    );
    assert_eq!(res.ok()["is_open"], true);
    let res = t.json("POST", &format!("{one}publish/"), Some(p.tok(0)), &json!({})).await;
    assert_failure(&res, StatusCode::CONFLICT, "Problem statement is already published.");
    let res = t.json("POST", &format!("{one}unpublish/"), Some(p.tok(0)), &json!({})).await;
    assert_eq!(
        (res.general(), res.ok()["status"].as_str()),
        (Some("Problem statement unpublished."), Some("Unpublished"))
    );
    let res = t.json("POST", &format!("{one}unpublish/"), Some(p.tok(0)), &json!({})).await;
    assert_failure(&res, StatusCode::CONFLICT, "Only a published problem statement can be unpublished.");
    sqlx::query("UPDATE problem_statement SET deadline = UTC_TIMESTAMP() - INTERVAL 1 HOUR WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = t.json("POST", &format!("{one}publish/"), Some(p.tok(0)), &json!({})).await;
    assert_failure(&res, StatusCode::CONFLICT, "Cannot publish a problem statement whose deadline has passed.");
    let actor = p.users[0].id.clone();
    let logged = sorted(audits(&t.pool, "problem_statement", &id).await);
    let expected = sorted(vec![
        (
            "PROBLEM_STATEMENT_PUBLISH".to_owned(),
            actor.clone(),
            json!({"status": "Draft"}),
            json!({"status": "Published"}),
        ),
        (
            "PROBLEM_STATEMENT_PUBLISH".to_owned(),
            actor.clone(),
            json!({"status": "Published"}),
            json!({"status": "Unpublished"}),
        ),
    ]);
    assert_eq!(logged, expected, "the audit keeps whole seconds, so the order within one is not kept");
    interaction(&t.pool, &id, &p.users[1], None).await;
    let res = t.get(&format!("{one}interactions/?status=trying"), Some(p.tok(0))).await;
    let listed = res.ok();
    assert_eq!(listed["counts"], json!({"Trying": 1, "Submitted": 0}));
    assert_eq!(listed["pagination"]["count"], 1);
    let row = &listed["data"][0];
    assert_eq!(
        (row["user_id"].as_str(), row["status"].as_str(), row["submission_url"].clone()),
        (Some(p.users[1].id.as_str()), Some("Trying"), Value::Null)
    );
    assert_eq!(t.get(&format!("{one}interactions/?status=SUBMITTED"), Some(p.tok(0))).await.ok()["data"], json!([]));
    let res = t.json("DELETE", &one, Some(p.tok(0)), &json!({})).await;
    assert_eq!(res.general(), Some("Problem statement deleted."));
    let logged = audits(&t.pool, "problem_statement", &id).await;
    assert_eq!(logged.iter().filter(|l| l.0 == "PROBLEM_STATEMENT_DELETE" && l.1 == actor).count(), 1);
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM problem_statement_interaction WHERE problem_statement_id = ?")
            .bind(&id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(left, 0, "the interactions go with it");
    drop_statements(&t.pool, &[id]).await;
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn an_admin_create_checks_its_links_and_tells_the_people_named() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "psad", 3).await;
    let staff = admin(&t.pool).await;
    let tok = token(&staff);
    let tok = Some(tok.as_str());
    let m = mark("ad");
    let name = format!("{m}a");
    let first = company(&t.pool, &p.users[0], "verified", &name).await;
    let pending = company(&t.pool, &p.users[2], "pending", &format!("{m}c")).await;
    let club: String =
        sqlx::query_scalar("SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id LIMIT 1")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let mentioned = &p.users[1];
    let path = format!("{PS}/admin/");
    let mut both = body(&format!("{m} both"));
    both["company_id"] = json!(first);
    both["community_id"] = json!(club);
    let res = t.json("POST", &path, tok, &both).await;
    assert_eq!(
        res.json["message"],
        json!({"general": [], "non_field_errors": ["Send either company_id or community_id, not both."]})
    );
    let mut gone = body(&format!("{m} gone"));
    gone["company_id"] = json!(pending);
    assert_failure(&t.json("POST", &path, tok, &gone).await, StatusCode::NOT_FOUND, "Verified company not found.");
    let mut nobody = body(&format!("{m} nobody"));
    nobody["muid"] = json!("nobody-at-all@mulearn");
    t.json("POST", &path, tok, &nobody).await.assert_bad("No user found with this muid.");
    let title = format!("{m} linked");
    let mut good = body(&title);
    good["company_id"] = json!(first);
    good["muid"] = json!(mentioned.muid);
    let made = t.json("POST", &path, tok, &good).await.ok().clone();
    let id = made["id"].as_str().unwrap().to_owned();
    assert_eq!((made["source"].as_str(), made["created_by"].as_str()), (Some("company"), Some(staff.id.as_str())));
    assert_eq!(made["on_behalf_of"], json!({"id": mentioned.id, "muid": mentioned.muid, "full_name": "Throwaway"}));
    assert_eq!(
        notes(&t.pool, mentioned).await,
        [(
            "Problem statement drafted for you".to_owned(),
            format!("A problem statement \"{title}\" was created on your behalf."),
            staff.id.clone()
        )]
    );
    let created = (
        "Problem statement created for your company".to_owned(),
        format!(
            "An admin created the problem statement \"{title}\" on behalf of {name}. It is in Draft; review and publish it."
        ),
        staff.id.clone(),
    );
    assert_eq!(notes(&t.pool, &p.users[0]).await, [created]);
    let res = t.get(&format!("{path}?source=COMPANY&search={m}"), tok).await;
    assert_eq!(res.ok()["pagination"]["count"], 1, "W4-PRJ-9");
    let one = format!("{path}{id}/");
    let res = t.json("DELETE", &format!("{one}interactions/{}/", mentioned.id), tok, &json!({})).await;
    assert_failure(&res, StatusCode::NOT_FOUND, "Interaction not found.");
    interaction(&t.pool, &id, mentioned, None).await;
    let res = t.json("DELETE", &format!("{one}interactions/{}/", mentioned.id), tok, &json!({})).await;
    assert_eq!(res.general(), Some("Interaction removed."));
    let res = t.get(&path, Some(p.tok(0))).await;
    assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    drop_statements(&t.pool, &[id]).await;
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn an_admin_relink_tells_each_company_and_the_person_named() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "psrl", 3).await;
    let staff = admin(&t.pool).await;
    let tok = token(&staff);
    let tok = Some(tok.as_str());
    let m = mark("rl");
    let (first_name, second_name) = (format!("{m}a"), format!("{m}b"));
    let first = company(&t.pool, &p.users[0], "verified", &first_name).await;
    let second = company(&t.pool, &p.users[1], "verified", &second_name).await;
    let club: (String, String) =
        sqlx::query_as("SELECT id, title FROM organization WHERE org_type = 'Community' ORDER BY id LIMIT 1")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let title = format!("{m} linked");
    let id = statement(&t.pool, &staff, Some(&first), "Draft", None, &title).await;
    let one = format!("{PS}/admin/{id}/");
    let note = |head: &str, text: String| (head.to_owned(), text, staff.id.clone());
    let res = t.json("PATCH", &one, tok, &json!({"company_id": second})).await;
    assert_eq!(res.ok()["company"]["id"], second.as_str());
    let assigned = note(
        "A problem statement was assigned to your company",
        format!("The problem statement \"{title}\" was assigned to {second_name}."),
    );
    assert_eq!(notes(&t.pool, &p.users[1]).await, [assigned]);
    let removed = note(
        "A problem statement was moved from your company",
        format!("The problem statement \"{title}\" is no longer linked to {first_name}."),
    );
    assert_eq!(notes(&t.pool, &p.users[0]).await, [removed]);
    let res = t.json("PATCH", &one, tok, &json!({"community_id": club.0, "company_id": ""})).await;
    let moved = res.ok();
    assert_eq!(
        (moved["source"].as_str(), moved["company"].clone()),
        (Some("community"), json!({"id": club.0, "name": club.1, "logo": null}))
    );
    assert_eq!(notes(&t.pool, &p.users[1]).await.len(), 2, "the second company hears it moved away");
    let mentioned = &p.users[2];
    let res = t.json("PATCH", &one, tok, &json!({"company_id": second, "muid": mentioned.muid})).await;
    assert_eq!(res.ok()["source"], "company");
    let added = note(
        "Added to a problem statement",
        format!("You were added to the problem statement \"{title}\" as the person it is on behalf of."),
    );
    assert_eq!(notes(&t.pool, mentioned).await, [added]);
    let res = t.json("PATCH", &one, tok, &json!({"muid": ""})).await;
    assert_eq!(res.ok()["on_behalf_of"], Value::Null);
    assert_eq!(notes(&t.pool, mentioned).await.len(), 1, "a cleared mention tells nobody");
    let res = t.json("PATCH", &one, tok, &json!({"title": format!("{m} retitled")})).await;
    assert_eq!(res.ok()["title"], format!("{m} retitled"));
    let updated = note(
        "Your company's problem statement was updated",
        format!("An admin updated the problem statement \"{title}\"."),
    );
    assert!(notes(&t.pool, &p.users[1]).await.contains(&updated), "told with the title before the edit");
    let res = t.json("PATCH", &one, tok, &json!({"community_id": "no-such-org"})).await;
    assert_failure(&res, StatusCode::NOT_FOUND, "Community not found.");
    drop_statements(&t.pool, &[id]).await;
    p.drop(&t.pool).await;
}
