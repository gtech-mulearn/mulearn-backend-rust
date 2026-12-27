//! `execom/`, `execom/<member_id>/`, `execom/roles/` and `execom/search/`: held offices of current members
//! only (W3-CMP-8); grants from the directory and Enabler only, every system and interest-group title refused
//! however it is spelt (B-Q5, W3-CMP-12); removals of execom links of current members only (B-Q4), the
//! Campus Lead and Lead Enabler through their transfers (B-Q2); audit rows and the Discord update after
//! commit (W3-CMP-7).

use campus::manage::execom::assign::{ENABLER_HERE, LEAD_HERE, NOT_MEMBER, REQUIRED, in_use, privileged, unknown};
use campus::manage::execom::remove::{ENABLER_HERE as KEEP_ENABLER, NO_LINK, NOT_HERE, OWN_LEAD};
use campus::manage::execom::search::NO_QUERY;
use campus::manage::{HAS_ROLE, execom::assign::ig_role};
use platform::permission::role::{CAMPUS_LEAD, LEAD_ENABLER};
use serde_json::json;

use super::{at, audits, first, holds, links};
use crate::campus::{Link, World};
use crate::common::TestApp;

#[tokio::test]
async fn the_execom_lists_held_offices_of_current_members() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mel").await;
    let college = w.lone_college("c", "W3MEL").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    let (treasurer, _) = w.office("Treasurer", &college, "W3ZD Treasurer").await;
    w.execom("W3ZD Treasurer").await;
    let asked = w.member("Asked", &college).await;
    w.role(&asked, "W3ZD Treasurer", Link::Pending, w.ago(1)).await;
    let (alumnus, _) = w.office("Alumnus", &college, "W3ZD Treasurer").await;
    w.alumnus(&alumnus, &college).await;
    let got = t.get(&at("execom/"), Some(&tok)).await.ok().clone();
    let rows = got["data"].as_array().unwrap();
    let mut people: Vec<&str> = rows.iter().map(|r| r["user_id"].as_str().unwrap()).collect();
    people.sort_unstable();
    let mut want = vec![lead.id.as_str(), treasurer.id.as_str()];
    want.sort_unstable();
    assert_eq!(people, want, "{got}");
    let row = rows.iter().find(|r| r["user_id"] == treasurer.id.as_str()).unwrap();
    let link = &links(&t.pool, &treasurer, "W3ZD Treasurer").await[0];
    assert_eq!(
        row,
        &json!({"id": link, "user_id": treasurer.id, "full_name": "Treasurer", "muid": treasurer.muid,
                "profile_pic": null, "role_title": "W3ZD Treasurer", "ig_name": null})
    );
    w.done().await;
}

#[tokio::test]
async fn grants_take_directory_titles_and_enabler_and_refuse_system_titles() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "meg").await;
    let college = w.lone_college("c", "W3MEG").await;
    let elsewhere = w.lone_college("e", "W3MEH").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    let member = w.member("Member", &college).await;
    let outsider = w.member("Outsider", &elsewhere).await;
    w.directory("W3ZD Treasurer", &lead).await;
    w.directory("W3ZD Used", &lead).await;
    w.role(&outsider, "W3ZD Used", Link::Held, w.ago(1)).await;
    let post = |title: &str| json!({"muid": member.muid, "role_title": title});
    t.json("POST", &at("execom/"), Some(&tok), &json!({"muid": member.muid})).await.assert_bad(REQUIRED);
    for title in ["admins", "ADMINS", " Ädmins ", "Zonal  Campus Lead", "mulearner"] {
        t.json("POST", &at("execom/"), Some(&tok), &post(title)).await.assert_bad(&privileged(title));
    }
    for title in ["web campusiglead", "AI IGLead", "WEB CampusIGCoLead"] {
        t.json("POST", &at("execom/"), Some(&tok), &post(title)).await.assert_bad(&ig_role(title));
    }
    let res = t
        .json("POST", &at("execom/"), Some(&tok), &json!({"muid": "rs-tmp-w3zd-x", "role_title": "W3ZD Treasurer"}))
        .await;
    res.assert_bad("User not found");
    let away = json!({"muid": outsider.muid, "role_title": "W3ZD Treasurer"});
    t.json("POST", &at("execom/"), Some(&tok), &away).await.assert_bad(NOT_MEMBER);
    t.json("POST", &at("execom/"), Some(&tok), &post("campus LEAD")).await.assert_bad(LEAD_HERE);
    t.json("POST", &at("execom/"), Some(&tok), &post("Lead  Enabler")).await.assert_bad(ENABLER_HERE);
    t.json("POST", &at("execom/"), Some(&tok), &post("W3ZD Nothing")).await.assert_bad(&unknown("W3ZD Nothing"));
    t.json("POST", &at("execom/"), Some(&tok), &post("W3ZD Used")).await.assert_bad(&in_use("W3ZD Used"));
    let res = t.json("POST", &at("execom/"), Some(&tok), &post("w3zd  treasurer")).await;
    assert_eq!(res.general(), Some("Role assigned successfully"), "{}", res.json);
    assert!(holds(&t.pool, &member, "W3ZD Treasurer").await);
    let flag: bool = sqlx::query_scalar("SELECT is_execom_role = 1 FROM role WHERE title = 'W3ZD Treasurer'")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(flag, "the new role is an execom role");
    t.upstream.wait_for_hook(&format!("user-role<|=|>update<|=|>{}", member.id)).await;
    let rows = audits(&t.pool, "CAMPUS_ROLE_GRANT", &lead).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].subject.as_deref(), Some(member.id.as_str()));
    assert_eq!(rows[0].new, json!({"role": "W3ZD Treasurer", "college": college, "role_created": true}));
    t.json("POST", &at("execom/"), Some(&tok), &post("W3ZD Treasurer")).await.assert_bad(HAS_ROLE);
    // An expired link holds nothing: the grant revives it instead of refusing.
    let expire = "UPDATE user_role_link l JOIN role r ON r.id = l.role_id
                  SET l.expires_at = UTC_TIMESTAMP() - INTERVAL 1 MINUTE WHERE l.user_id = ? AND r.title = 'W3ZD Treasurer'";
    sqlx::query(expire).bind(&member.id).execute(&t.pool).await.unwrap();
    let res = t.json("POST", &at("execom/"), Some(&tok), &post("W3ZD Treasurer")).await;
    assert_eq!(res.general(), Some("Role assigned successfully"), "{}", res.json);
    let left: Option<chrono::NaiveDateTime> = sqlx::query_scalar(
        "SELECT l.expires_at FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = 'W3ZD Treasurer'",
    )
    .bind(&member.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(left, None, "the same link, revived without an end");
    w.done().await;
}

#[tokio::test]
async fn removals_take_execom_links_of_current_members_only() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mer").await;
    let college = w.lone_college("c", "W3MER").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    let (enabler, _) = w.office("LE", &college, LEAD_ENABLER).await;
    let (plain, _) = w.office("Plain", &college, "W3ZD Plain").await;
    let (treasurer, _) = w.office("Treasurer", &college, "W3ZD Treasurer").await;
    let (alumnus, _) = w.office("Alumnus", &college, "W3ZD Treasurer").await;
    w.alumnus(&alumnus, &college).await;
    w.execom("W3ZD Treasurer").await;
    let ig = w.ig("g", "W3ZD Remove Group", "ZW3R", "coder").await;
    let (co, _) = w.office("Co", &college, "ZW3R CampusIGCoLead").await;
    w.execom("ZW3R CampusIGCoLead").await;
    w.chapter("ch", &college, &ig, None, true, w.ago(9)).await;
    sqlx::query("UPDATE campus_ig_chapter SET co_lead_id = ? WHERE id = ?")
        .bind(&co.id)
        .bind(w.id("ch"))
        .execute(&t.pool)
        .await
        .unwrap();
    let delete = |link: &str| at(&format!("execom/{link}/"));
    t.json("DELETE", &delete("w3zd-nothing"), Some(&tok), &json!({})).await.assert_bad(NO_LINK);
    let own = first(&t.pool, &lead, CAMPUS_LEAD).await;
    t.json("DELETE", &delete(&own), Some(&tok), &json!({})).await.assert_bad(OWN_LEAD);
    let le = first(&t.pool, &enabler, LEAD_ENABLER).await;
    t.json("DELETE", &delete(&le), Some(&tok), &json!({})).await.assert_bad(KEEP_ENABLER);
    for (f, title) in [(&plain, "W3ZD Plain"), (&alumnus, "W3ZD Treasurer")] {
        let link = first(&t.pool, f, title).await;
        t.json("DELETE", &delete(&link), Some(&tok), &json!({})).await.assert_bad(NOT_HERE);
    }
    let link = first(&t.pool, &treasurer, "W3ZD Treasurer").await;
    let res = t.json("DELETE", &delete(&link), Some(&tok), &json!({})).await;
    assert_eq!(res.general(), Some("Role removed successfully"), "{}", res.json);
    assert_eq!(links(&t.pool, &treasurer, "W3ZD Treasurer").await, Vec::<String>::new());
    t.upstream.wait_for_hook(&format!("user-role<|=|>update<|=|>{}", treasurer.id)).await;
    let rows = audits(&t.pool, "CAMPUS_ROLE_REMOVE", &lead).await;
    assert_eq!((rows.len(), rows[0].entity_id.as_str()), (1, link.as_str()));
    assert_eq!(rows[0].old, json!({"role": "W3ZD Treasurer", "college": college}));
    let seat = first(&t.pool, &co, "ZW3R CampusIGCoLead").await;
    t.json("DELETE", &delete(&seat), Some(&tok), &json!({})).await.ok();
    let co_lead: Option<String> = sqlx::query_scalar("SELECT co_lead_id FROM campus_ig_chapter WHERE id = ?")
        .bind(w.id("ch"))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(co_lead, None, "the chapter's co-lead seat is cleared");
    let (other_lead, _) = w.campus_lead("Other Lead", &college).await;
    let theirs = first(&t.pool, &other_lead, CAMPUS_LEAD).await;
    t.json("DELETE", &delete(&theirs), Some(&tok), &json!({}))
        .await
        .assert_bad(campus::manage::execom::remove::LEAD_HERE);
    w.done().await;
}

#[tokio::test]
async fn the_directory_lists_plain_titles_and_adds_them_once() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "med").await;
    let college = w.lone_college("c", "W3MED").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    w.directory("W3ZD Treasurer", &lead).await;
    // System titles in the directory stay out: a fixed title and every interest group pattern.
    for title in ["W3ZD CampusIGLead", "W3ZD IGLead", LEAD_ENABLER] {
        w.directory(title, &lead).await;
    }
    let got = t.get(&at("execom/roles/"), Some(&tok)).await.ok().clone();
    let titles: Vec<&str> = got["data"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(titles.contains(&"W3ZD Treasurer") && titles.contains(&"Enabler"), "{got}");
    for hidden in ["W3ZD CampusIGLead", "W3ZD IGLead", LEAD_ENABLER] {
        assert!(!titles.contains(&hidden), "{hidden}: {got}");
    }
    assert!(titles.windows(2).all(|p| p[0] < p[1]), "sorted, each once");
    let post = |title: &str| json!({"role_title": title});
    let res = t.json("POST", &at("execom/roles/"), Some(&tok), &post("  w3zd   new  role ")).await;
    assert_eq!(res.general(), Some("Role created successfully"), "{}", res.json);
    let made = res.ok().clone();
    assert_eq!(made["title"], "W3Zd New Role");
    let again = t.json("POST", &at("execom/roles/"), Some(&tok), &post("W3ZD NEW ROLE")).await;
    assert_eq!((again.general(), again.ok()), (Some("Role already exists"), &made));
    t.json("POST", &at("execom/roles/"), Some(&tok), &json!({})).await.assert_bad("role_title is required");
    for title in ["enabler", "Campus Lead", "Admins"] {
        let want = format!("Cannot create highly privileged system role: {title}");
        t.json("POST", &at("execom/roles/"), Some(&tok), &post(title)).await.assert_bad(&want);
    }
    let res = t.json("POST", &at("execom/roles/"), Some(&tok), &post("ai  campusiglead")).await;
    res.assert_bad(&campus::manage::execom::catalog::ig_role("ai campusiglead"));
    let long = format!("W3ZD {}", "x".repeat(80));
    t.json("POST", &at("execom/roles/"), Some(&tok), &post(&long))
        .await
        .assert_bad(&campus::manage::execom::catalog::too_long());
    w.done().await;
}

#[tokio::test]
async fn the_search_finds_current_members_by_name_or_muid() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mes").await;
    let college = w.lone_college("c", "W3MES").await;
    let elsewhere = w.lone_college("e", "W3MET").await;
    let (_, tok) = w.campus_lead("Lead", &college).await;
    let found = w.member("W3ZD Zebedée", &college).await;
    let alumnus = w.member("W3ZD Zebedee Old", &college).await;
    w.alumnus(&alumnus, &college).await;
    w.member("W3ZD Zebedee Away", &elsewhere).await;
    t.get(&at("execom/search/?q=%20"), Some(&tok)).await.assert_bad(NO_QUERY);
    let res = t.get(&at("execom/search/?q=%20zebedee%20"), Some(&tok)).await;
    assert_eq!(
        res.ok(),
        &json!({"data": [{"id": found.id, "full_name": "W3ZD Zebedée", "muid": found.muid, "profile_pic": null}]})
    );
    let by_muid = t.get(&at(&format!("execom/search/?q={}", found.muid.to_uppercase())), Some(&tok)).await;
    assert_eq!(by_muid.ok()["data"][0]["id"], found.id.as_str());
    w.done().await;
}
