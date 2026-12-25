//! `profile/`: which company a caller acts for (owner ruling Q3: owned,
//! then the newest accepted co-admin link, then the newest mentor grant;
//! `company_id` picks one of those, W4-COM-2), the inactive mentor refused
//! (Q1), and the owner's edits: the slug stays (Q7, W4-COM-18) and a change
//! of the legal details is audited and reported to the Admins.

use companies::actor::MENTOR_INACTIVE;
use companies::form::NAME_TAKEN;
use companies::profile::{NOT_FOUND, UPDATED};
use serde_json::json;

use super::{C, Crew, audits, coded, column, company, fields, link, mark, mentor, note, notes};
use crate::common::{TestApp, adding_accounts, admin};

#[tokio::test]
async fn who_acts_for_which_company() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "act", 6).await;
    let mk = mark("act");
    let (a, a_org) = company(&t.pool, &crew.users[0], "verified", &format!("{mk}a")).await;
    let (b, _) = company(&t.pool, &crew.users[1], "verified", &format!("{mk}b")).await;
    let (cid, c_org) = company(&t.pool, &crew.users[2], "verified", &format!("{mk}c")).await;
    let (pending, _) = company(&t.pool, &crew.users[5], "pending", &format!("{mk}p")).await;
    // Account 3: co-admin of a (older) and b (newer), mentor of c.
    link(&t.pool, &a, &crew.users[3], &crew.users[0], "Accepted").await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    link(&t.pool, &b, &crew.users[3], &crew.users[1], "Accepted").await;
    link(&t.pool, &pending, &crew.users[3], &crew.users[5], "Accepted").await;
    mentor(&t.pool, &crew.users[3], &c_org, true).await;
    // Account 1 owns b and is a co-admin of a too; account 4 is an inactive mentor of a.
    link(&t.pool, &a, &crew.users[1], &crew.users[0], "Accepted").await;
    mentor(&t.pool, &crew.users[4], &a_org, false).await;
    let profile = |i: usize, q: &str| {
        let (t, tok, q) = (&t, crew.tok(i).to_owned(), q.to_owned());
        async move { t.get(&format!("{C}/profile/{q}"), Some(&tok)).await }
    };
    let shows = |res: crate::common::Res, id: &str| assert_eq!(res.ok()["id"], json!(id), "{}", res.json);
    shows(profile(0, "").await, &a);
    shows(profile(1, "").await, &b);
    shows(profile(1, &format!("?company_id={a}")).await, &a);
    shows(profile(3, "").await, &b);
    shows(profile(3, "?company_id=%20").await, &b);
    shows(profile(3, &format!("?company_id={a}")).await, &a);
    shows(profile(3, &format!("?company_id=%20{cid}%20")).await, &cid);
    coded(&profile(3, &format!("?company_id={pending}")).await, 404, NOT_FOUND);
    coded(&profile(0, &format!("?company_id={b}")).await, 404, NOT_FOUND);
    coded(&profile(4, "").await, 403, MENTOR_INACTIVE);
    coded(&profile(5, "").await, 404, NOT_FOUND);
    sqlx::query("UPDATE company SET status = 'deactivated' WHERE id = ?").bind(&b).execute(&t.pool).await.unwrap();
    shows(profile(3, "").await, &a);
    shows(profile(1, "").await, &a);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn the_owner_edits_the_profile() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "prof", 3).await;
    let m = mark("prof");
    let (id, org) = company(&t.pool, &crew.users[0], "verified", &m).await;
    let other = format!("{m}o");
    company(&t.pool, &crew.users[2], "verified", &other).await;
    link(&t.pool, &id, &crew.users[1], &crew.users[0], "Accepted").await;
    let path = format!("{C}/profile/");
    let res = t.get(&path, Some(crew.tok(1))).await;
    let keys: Vec<&str> = res.ok().as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "company_user_id",
            "company_user_name",
            "company_user_email",
            "name",
            "logo",
            "description",
            "short_pitch",
            "industry_sector",
            "website_link",
            "email",
            "slug",
            "status",
            "location",
            "district",
            "district_name",
            "state",
            "country",
            "company_size",
            "linkedin_url",
            "founded_year",
            "remote_policy",
            "culture_text",
            "tech_stack",
            "perks",
            "testimonials",
            "gallery",
            "rejection_reason",
            "verification_requested_at",
            "verified_at",
            "created_at",
            "updated_at",
            "profile_completeness",
            "verification_sla_message",
            "publish_impact_report",
        ]
    );
    assert_eq!((&res.ok()["perks"], &res.ok()["verification_sla_message"]), (&json!([]), &json!(null)));
    let edit = |i: usize, body: serde_json::Value| {
        let (t, tok, path) = (&t, crew.tok(i).to_owned(), &path);
        async move { t.json("PATCH", path, Some(&tok), &body).await }
    };
    coded(&edit(1, json!({"short_pitch": "Hi."})).await, 404, NOT_FOUND);
    let res = edit(0, json!({"short_pitch": "We ship."})).await;
    assert_eq!((res.general(), &res.ok()["short_pitch"]), (Some(UPDATED), &json!("We ship.")));
    assert_eq!(audits(&t.pool, &id).await, [], "no watched field changed");
    let renamed = format!("{m}x");
    let res = edit(0, json!({"name": renamed, "tax_id": "TX-1", "legal_name": null})).await;
    assert_eq!(res.ok()["name"], json!(renamed));
    assert_eq!(column(&t.pool, "company", "slug", &id).await, Some(m.clone()), "the slug stays (Q7)");
    assert_eq!(column(&t.pool, "organization", "title", &org).await, Some(renamed.clone()));
    assert_eq!(
        audits(&t.pool, &id).await,
        [(
            "COMPANY_UPDATE".to_owned(),
            crew.id(0).to_owned(),
            json!({"name": m, "tax_id": null}),
            json!({"name": renamed, "tax_id": "TX-1"})
        )]
    );
    let admin = admin(&t.pool).await;
    let changed = note("Company Details Changed", &format!("\"{renamed}\" changed its name, tax_id."));
    assert_eq!(notes(&t.pool, &admin.id, &id).await, [changed]);
    fields(&edit(0, json!({"name": other})).await, json!({"name": [NAME_TAKEN]}));
    fields(&edit(0, json!({"status": "verified"})).await, json!({"status": ["Unknown field."]}));
    let res = t.get(&format!("{C}/profile/public/{m}/"), None).await;
    assert_eq!(res.ok()["name"], json!(renamed), "the old link still opens the page");
    crate::projects::assert_405(&t, Some(crew.tok(0)), &[("POST", path.clone()), ("PUT", path.clone())]).await;
    crew.drop(&t.pool).await;
}
