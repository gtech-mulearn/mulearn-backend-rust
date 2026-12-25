//! Opportunities: who may post (an active profile and the target's grant),
//! the strict form (W4-MEN-23: an `http(s)` link, start before end), the
//! audit, management by current scope only (W4-MEN-11), the draft to
//! published to closed path, the archive, and the public list (published,
//! not ended, not of a deactivated mentor; W4-MEN-10) with its limit.

use axum::body::Body;
use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::{Value, json};

use super::kit::{cell, ids, posts, set_active};
use super::{M, Team, mentor};
use crate::common::{TestApp, adding_accounts, assert_burst, request};
use crate::companies::{coded, done, fields};
use crate::projects::assert_failure;

const NO_GRANT: &str = "You do not hold an active mentor grant for that IG/org.";

fn opening(target: &Value, title: &str) -> Value {
    let mut body = json!({"type": "INTERNSHIP", "title": title, "description": "Six weeks", "application_url": "https://jobs.example.org/a"});
    for (k, v) in target.as_object().unwrap() {
        body[k] = v.clone();
    }
    body
}

#[tokio::test]
async fn posting_needs_an_active_profile_and_the_targets_grant() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "opp", 4).await;
    let ((ig, _), (other, _)) = (super::ig(&t.pool, 10).await, super::ig(&t.pool, 11).await);
    let (_, company) = team.company(&t.pool, 1, "verified", "co").await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(1), "COMPANY_MENTOR", &company, Some(true)).await;
    mentor(&t.pool, team.user(2), "IG_MENTOR", &ig, Some(false)).await;
    let path = format!("{M}/opportunities/");
    let title = format!("{} intern", team.mark);
    let mine = opening(&json!({"ig": ig}), &title);
    assert_failure(
        &t.json("POST", &path, Some(team.tok(3)), &mine).await,
        StatusCode::FORBIDDEN,
        ROLE_REQUIRED_MESSAGE,
    );
    let res = t.json("POST", &path, Some(team.tok(2)), &mine).await;
    coded(&res, 403, "Your mentor account is deactivated and cannot post opportunities.");
    let tok = Some(team.tok(0));
    for target in [json!({"ig": other}), json!({}), json!({"ig": ig, "org": company}), json!({"org": company})] {
        coded(&t.json("POST", &path, tok, &opening(&target, &title)).await, 403, NO_GRANT);
    }
    let mut odd = mine.clone();
    odd["status"] = json!("PUBLISHED");
    fields(&t.json("POST", &path, tok, &odd).await, json!({"status": ["Unknown field."]}));
    let res = t.json("POST", &path, tok, &json!({"ig": ig})).await;
    fields(
        &res,
        json!({"type": ["This field is required."], "title": ["This field is required."],
               "description": ["This field is required."]}),
    );
    let mut ftp = mine.clone();
    ftp["application_url"] = json!("ftp://jobs.example.org/a");
    fields(&t.json("POST", &path, tok, &ftp).await, json!({"application_url": ["Enter a valid URL."]}));
    let mut backwards = mine.clone();
    backwards["starts_at"] = json!("2027-02-01T00:00:00Z");
    backwards["ends_at"] = json!("2027-01-01T00:00:00Z");
    let res = t.json("POST", &path, tok, &backwards).await;
    fields(&res, json!({"non_field_errors": ["Opportunity start time must be before end time."]}));
    backwards["starts_at"] = json!("2027-01-01T00:00:00Z");
    let res = t.json("POST", &path, tok, &backwards).await;
    fields(&res, json!({"non_field_errors": ["Opportunity start time must be before end time."]}));
    let res = t.json("POST", &path, tok, &mine).await;
    assert_eq!(res.general(), Some("Opportunity created successfully."), "{}", res.json);
    let made = res.ok().clone();
    let id = made["id"].as_str().unwrap().to_owned();
    assert_eq!(made["status"], "DRAFT");
    assert_eq!(made["ig"], ig.as_str());
    assert!(made["ig_name"].is_string(), "{made}");
    assert_eq!(made["org"], Value::Null);
    assert_eq!(made["created_by_name"], team.name(0));
    assert_eq!(posts(&t.pool, &id).await, [json!({"status": "DRAFT", "title": title})]);
    // A company mentor posts for their company.
    let res = t.json("POST", &path, Some(team.tok(1)), &opening(&json!({"org": company}), &title)).await;
    let theirs = res.ok()["id"].as_str().unwrap().to_owned();
    assert!(res.ok()["org_name"].is_string(), "{}", res.json);
    // Each sees what their scopes cover.
    let list = format!("{path}?search={}", team.mark);
    assert_eq!(ids(t.get(&list, tok).await.ok()), [id.as_str()]);
    assert_eq!(ids(t.get(&list, Some(team.tok(1))).await.ok()), [theirs.as_str()]);
    coded(&t.get(&format!("{path}{theirs}/"), tok).await, 404, "Opportunity not found.");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn a_draft_is_published_closed_and_archived_by_its_scope() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "opl", 2).await;
    let (ig, _) = super::ig(&t.pool, 13).await;
    let (_, grant) = mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    let tok = Some(team.tok(0));
    let path = format!("{M}/opportunities/");
    let title = format!("{} hack", team.mark);
    let id =
        t.json("POST", &path, tok, &opening(&json!({"ig": ig}), &title)).await.ok()["id"].as_str().unwrap().to_owned();
    let one = format!("{path}{id}/");
    let public = format!("{path}public/?search={}", team.mark);
    let shown = |res: crate::common::Res| ids(res.ok());
    // Edits are strict; the link and the order are checked.
    fields(&t.json("PATCH", &one, tok, &json!({"ig": ig})).await, json!({"ig": ["Unknown field."]}));
    let res = t.json("PATCH", &one, tok, &json!({"application_url": "jobs.example.org"})).await;
    fields(&res, json!({"application_url": ["Enter a valid URL."]}));
    t.json("PATCH", &one, tok, &json!({"ends_at": "2020-01-01T00:00:00Z"})).await.ok();
    let res = t.json("PATCH", &one, tok, &json!({"starts_at": "2021-01-01T00:00:00Z"})).await;
    fields(&res, json!({"non_field_errors": ["Opportunity start time must be before end time."]}));
    let res = t.json("PATCH", &one, tok, &json!({"title": format!("{title} 2"), "ends_at": null})).await;
    assert_eq!(res.general(), Some("Opportunity updated successfully."), "{}", res.json);
    assert_eq!(res.ok()["title"], format!("{title} 2"));
    assert_eq!(res.ok()["ends_at"], Value::Null);
    // Draft: not public, not closable.
    assert_eq!(shown(t.get(&public, None).await), Vec::<String>::new());
    t.json("POST", &format!("{one}close/"), tok, &json!({}))
        .await
        .assert_bad("Only published opportunities can be closed.");
    done(&t.json("POST", &format!("{one}publish/"), tok, &json!({})).await, "Opportunity published successfully.");
    t.json("POST", &format!("{one}publish/"), tok, &json!({}))
        .await
        .assert_bad("Only draft opportunities can be published.");
    let logged = posts(&t.pool, &id).await;
    assert!(logged.len() == 2 && logged.contains(&json!({"status": "PUBLISHED"})), "{logged:?}");
    assert_eq!(shown(t.get(&public, None).await), [id.as_str()]);
    assert_eq!(shown(t.get(&format!("{public}&ig_id={ig}"), None).await), [id.as_str()]);
    assert_eq!(shown(t.get(&format!("{public}&ig_id=other"), None).await), Vec::<String>::new());
    // An ended opening leaves the public list.
    let ends = |at: &'static str| {
        let (pool, id) = (&t.pool, &id);
        async move {
            sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE ig_opportunity SET ends_at = {at} WHERE id = ?")))
                .bind(id)
                .execute(pool)
                .await
                .unwrap();
        }
    };
    ends("UTC_TIMESTAMP() - INTERVAL 1 MINUTE").await;
    assert_eq!(shown(t.get(&public, None).await), Vec::<String>::new());
    ends("NULL").await;
    // A deactivated mentor's openings leave the public list, and they cannot act.
    set_active(&t.pool, team.user(0), false).await;
    assert_eq!(shown(t.get(&public, None).await), Vec::<String>::new());
    coded(
        &t.json("POST", &format!("{one}close/"), tok, &json!({})).await,
        403,
        "Your mentor account is deactivated and cannot close opportunities.",
    );
    let res = t.json("PATCH", &one, tok, &json!({"title": "x"})).await;
    coded(&res, 403, "Your mentor account is deactivated and cannot edit opportunities.");
    set_active(&t.pool, team.user(0), true).await;
    // Without the grant the author manages it no more (W4-MEN-11).
    sqlx::query("UPDATE mentor_scope_grant SET is_active = 0 WHERE id = ?")
        .bind(&grant)
        .execute(&t.pool)
        .await
        .unwrap();
    coded(&t.get(&one, tok).await, 404, "Opportunity not found.");
    assert_eq!(t.get(&format!("{path}?search={}", team.mark), tok).await.ok()["pagination"]["count"], 0);
    coded(&t.json("DELETE", &one, tok, &json!({})).await, 404, "Opportunity not found.");
    sqlx::query("UPDATE mentor_scope_grant SET is_active = 1 WHERE id = ?")
        .bind(&grant)
        .execute(&t.pool)
        .await
        .unwrap();
    done(&t.json("POST", &format!("{one}close/"), tok, &json!({})).await, "Opportunity closed successfully.");
    assert_eq!(shown(t.get(&public, None).await), Vec::<String>::new());
    done(&t.json("DELETE", &one, tok, &json!({})).await, "Opportunity archived successfully.");
    assert_eq!(cell(&t.pool, "ig_opportunity", "status", &id).await.as_deref(), Some("ARCHIVED"));
    assert_eq!(posts(&t.pool, &id).await.len(), 2);
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_public_list_allows_sixty_a_minute_per_client() {
    let Some(t) = TestApp::start().await else { return };
    let from = |ip: &str| {
        request("GET", &format!("{M}/opportunities/public/?search=w4c-nobody"), None)
            .header("x-forwarded-for", ip)
            .body(Body::empty())
            .unwrap()
    };
    let rate = platform::throttle::Rate::per_minute(60);
    let start = std::time::Instant::now();
    let mut served = 0;
    let res = loop {
        let res = t.call(from("198.51.100.61")).await;
        if res.status != StatusCode::OK {
            break res;
        }
        served += 1;
        assert!(served <= rate.limit * 2, "never throttled after {served}");
    };
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert_burst(rate, served, start.elapsed());
    assert_eq!(t.call(from("198.51.100.62")).await.status, StatusCode::OK);
}
