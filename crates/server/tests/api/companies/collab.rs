//! Collaborations: the company posts, lists and withdraws; campus and IG
//! leads see their invites, claim open posts and answer, and an accepted
//! post tied to an event makes the target its collaborator once.

use companies::collab::own::NO_COMPANY;
use companies::staff::MANAGERS;
use platform::permission::role;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::kit::{college, drop_ig, drop_org, ig, member, told};
use super::{C, Crew, anonymous, coded, column, company, done, link, mark, mentor};
use crate::common::{TestApp, adding_accounts, fraction, grant};
use crate::events::{cleanup, event};

const OWNER: usize = 0;
const CO: usize = 1;
const MENTOR: usize = 2;
const STRANGER: usize = 3;
const IG_LEAD: usize = 4;
const CAMPUS_LEAD: usize = 5;

/// Makes `crew`'s IG lead the lead of `group`; the title granted.
async fn ig_lead(pool: &MySqlPool, crew: &Crew, group: &str) -> String {
    let code: String =
        sqlx::query_scalar("SELECT code FROM interest_group WHERE id = ?").bind(group).fetch_one(pool).await.unwrap();
    let title = format!("{code}{}", role::PER_IG_LEAD_SUFFIX);
    grant(pool, &crew.users[IG_LEAD], &title, true, true).await;
    title
}

/// Removes the roles a test created, after their links went.
async fn drop_role(pool: &MySqlPool, title: &str) {
    sqlx::query("DELETE FROM user_role_link WHERE role_id IN (SELECT id FROM role WHERE title = ?)")
        .bind(title)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM role WHERE title = ?").bind(title).execute(pool).await.unwrap();
}

fn post(kind: &str, title: &str, target: Option<(&str, &str)>, event: Option<&str>) -> Value {
    let mut body = json!({"collab_type": kind, "title": title, "description": "Let us build it"});
    if let Some((target_type, id)) = target {
        body["target_type"] = json!(target_type);
        body["target_org_id"] = json!(id);
    }
    if let Some(event) = event {
        body["event_id"] = json!(event);
    }
    body
}

#[tokio::test]
async fn companies_post_list_and_withdraw_collaborations() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "cop", 5).await;
    let u = &crew.users;
    let name = mark("cop");
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &name).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[MENTOR], &org, true).await;
    let group = ig(&t.pool, &u[OWNER], &mark("ig")).await;
    let title = ig_lead(&t.pool, &crew, &group).await;
    let path = format!("{C}/collaborations/");
    let tok = Some(crew.tok(OWNER));

    for who in [MENTOR, STRANGER] {
        let res = t.json("POST", &path, Some(crew.tok(who)), &post("EVENT_COHOST", "Hack", None, None)).await;
        coded(&res, 403, MANAGERS);
        coded(&t.get(&path, Some(crew.tok(who))).await, 403, NO_COMPANY);
    }
    for (body, text) in [
        (json!({"title": "Hack"}), "Invalid collab_type."),
        (json!({"collab_type": "EVENT_COHOST", "title": ""}), "title is required."),
        (post("EVENT_COHOST", "Hack", Some(("ORG", &group)), None), "Invalid target_type."),
        (post("EVENT_COHOST", "Hack", Some(("IG", "missing")), None), "Invalid target_org_id."),
        (post("EVENT_COHOST", "Hack", Some(("CAMPUS", &group)), None), "Invalid target_org_id."),
    ] {
        t.json("POST", &path, tok, &body).await.assert_bad(text);
    }
    let res = t.json("POST", &path, tok, &post("EVENT_COHOST", &"t".repeat(201), None, None)).await;
    assert!(res.json["message"]["title"].is_array(), "{}", res.json);
    let res = t.json("POST", &path, tok, &post("EVENT_COHOST", "Hack", None, Some("missing"))).await;
    coded(&res, 404, "Event not found for this company.");

    let res =
        t.json("POST", &path, tok, &post("IG_SPONSORSHIP", "Sponsor the group", Some(("IG", &group)), None)).await;
    assert_eq!(res.general(), Some("Collaboration posted successfully."));
    let pending = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(res.ok(), &json!({"id": pending, "status": "PENDING"}));
    let told_lead = told(&t.pool, crew.id(IG_LEAD), "New Collaboration Proposal").await;
    assert_eq!(told_lead, [format!("{name} has proposed a collaboration: Sponsor the group.")]);
    let res = t.json("POST", &path, Some(crew.tok(CO)), &post("MENTORSHIP_EXCHANGE", "Open call", None, None)).await;
    assert_eq!(res.ok()["status"], "OPEN");
    let open = res.ok()["id"].as_str().unwrap().to_owned();

    let res = t.get(&path, Some(crew.tok(CO))).await;
    let body = res.ok();
    assert_eq!(body["pagination"]["count"], 2, "{body}");
    assert_eq!(
        body["data"][1],
        json!({
            "id": pending, "company_name": name, "company_logo": null, "collab_type": "IG_SPONSORSHIP",
            "title": "Sponsor the group", "description": "Let us build it", "target_type": "IG",
            "target_org_id": group, "event_id": null, "status": "PENDING", "responded_by_name": null,
            "responded_at": null, "rejection_reason": null, "created_at": body["data"][1]["created_at"],
        })
    );
    let res = t.get(&format!("{path}?search=open%20call"), tok).await;
    assert_eq!(res.ok()["data"][0]["id"], open.as_str());
    assert_eq!(res.ok()["pagination"]["count"], 1);

    for n in 0..3 {
        let res = t.json("POST", &path, tok, &post("EVENT_COHOST", &format!("Extra {n}"), None, None)).await;
        assert_eq!(res.ok()["status"], "OPEN");
    }
    let res = t.json("POST", &path, tok, &post("EVENT_COHOST", "One too many", None, None)).await;
    coded(&res, 429, "You already have 5 open/pending collaboration posts. Resolve those before posting more.");

    let one = format!("{path}{open}/");
    let refusal = "You are not authorized to withdraw this collaboration.";
    for who in [MENTOR, STRANGER] {
        coded(&t.json("DELETE", &one, Some(crew.tok(who)), &json!({})).await, 403, refusal);
    }
    done(&t.json("DELETE", &one, Some(crew.tok(CO)), &json!({})).await, "Collaboration withdrawn successfully.");
    assert_eq!(column(&t.pool, "company_collaboration", "status", &open).await.as_deref(), Some("WITHDRAWN"));
    t.json("DELETE", &one, tok, &json!({})).await.assert_bad("Only an open or pending collaboration can be withdrawn.");
    coded(&t.json("DELETE", &format!("{path}missing/"), tok, &json!({})).await, 404, "Collaboration not found.");
    let res = t.json("POST", &path, tok, &post("EVENT_COHOST", "Room again", None, None)).await;
    assert_eq!(res.ok()["status"], "OPEN");

    crew.drop(&t.pool).await;
    drop_role(&t.pool, &title).await;
    drop_ig(&t.pool, &group).await;
}

#[tokio::test]
async fn leads_answer_invites_and_claim_open_posts() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "coa", 6).await;
    let u = &crew.users;
    let m = mark("coa");
    let name = mark("coa");
    let (_, org) = company(&t.pool, &u[OWNER], "verified", &name).await;
    let show =
        event(&t.pool, &m, "Expo", &u[OWNER], &[("organiser_type", "company"), ("organiser_org_id", &org)]).await;
    let group = ig(&t.pool, &u[OWNER], &mark("ig")).await;
    let title = ig_lead(&t.pool, &crew, &group).await;
    let col = college(&t.pool, &u[OWNER], &mark("college")).await;
    member(&t.pool, &u[CAMPUS_LEAD], &col, None).await;
    grant(&t.pool, &u[CAMPUS_LEAD], role::CAMPUS_LEAD, true, true).await;
    let path = format!("{C}/collaborations/");
    let tok = Some(crew.tok(OWNER));
    let make = |body: Value| {
        let (t, path) = (&t, &path);
        async move { t.json("POST", path, tok, &body).await.ok()["id"].as_str().unwrap().to_owned() }
    };
    let to_ig = make(post("EVENT_COHOST", &format!("{m} to group"), Some(("IG", &group)), Some(&show))).await;
    let to_campus = make(post("CAMPUS_PARTNERSHIP", &format!("{m} to campus"), Some(("CAMPUS", &col)), None)).await;
    let open = make(post("EVENT_COHOST", &format!("{m} open"), None, Some(&show))).await;
    let theirs =
        event(&t.pool, &m, "Fair", &u[OWNER], &[("organiser_type", "company"), ("organiser_org_id", &col)]).await;
    let res = t.json("POST", &path, tok, &post("EVENT_COHOST", "Not ours", None, Some(&theirs))).await;
    coded(&res, 404, "Event not found for this company.");
    let (ig_tok, campus_tok) = (Some(crew.tok(IG_LEAD)), Some(crew.tok(CAMPUS_LEAD)));

    let res = t.get(&format!("{path}discover/?search={m}"), Some(crew.tok(STRANGER))).await;
    let ids: Vec<&Value> = res.ok()["data"].as_array().unwrap().iter().map(|k| &k["id"]).collect();
    assert_eq!(ids, [&json!(open)]);
    let res = t.get(&format!("{path}discover/?search={m}&collab_type=IG_SPONSORSHIP"), tok).await;
    assert_eq!(res.ok()["pagination"]["count"], 0);
    anonymous(&t.get(&format!("{path}discover/"), None).await);
    let incoming = |tok| {
        let (t, path) = (&t, &path);
        async move {
            let res = t.get(&format!("{path}incoming/"), tok).await;
            res.ok().as_array().unwrap().iter().map(|k| k["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
        }
    };
    assert_eq!(incoming(ig_tok).await, std::slice::from_ref(&to_ig));
    assert_eq!(incoming(campus_tok).await, std::slice::from_ref(&to_campus));
    assert_eq!(incoming(Some(crew.tok(STRANGER))).await, Vec::<String>::new());

    let answer = |id: &str| format!("{path}{id}/respond/");
    let refusal = "You are not authorized to respond on behalf of this campus/IG.";
    for who in [STRANGER, CAMPUS_LEAD, OWNER] {
        coded(&t.json("POST", &answer(&to_ig), Some(crew.tok(who)), &json!({})).await, 403, refusal);
    }
    let res = t.json("POST", &answer(&to_ig), ig_tok, &json!({"accept": "yes"})).await;
    assert_eq!(res.json["message"]["accept"], json!(["Must be a valid boolean."]), "{}", res.json);
    let res = t.json("POST", &answer(&to_ig), ig_tok, &json!({"accept": true})).await;
    assert_eq!(res.general(), Some("Collaboration accepted successfully."));
    assert_eq!(res.ok(), &json!({"status": "ACCEPTED", "event_connection_created": true}));
    // Django's whole second.
    assert_eq!(fraction(&t.pool, "company_collaboration", "responded_at", &to_ig).await, Some(0));
    let wired: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT CAST(entity_type AS CHAR), entity_id, role_label FROM events_connection WHERE event_id = ?",
    )
    .bind(&show)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(wired, [("collab_ig".into(), group.clone(), "EVENT_COHOST".into())]);
    assert_eq!(
        told(&t.pool, crew.id(OWNER), "Collaboration Accepted").await,
        [format!("\"{m} to group\" was accepted.")]
    );
    let res = t.json("POST", &answer(&to_ig), ig_tok, &json!({})).await;
    res.assert_bad("This collaboration is no longer open for a response.");
    assert_eq!(incoming(ig_tok).await, Vec::<String>::new());

    let decline = json!({"accept": false, "rejection_reason": "Exams this month"});
    let res = t.json("POST", &answer(&to_campus), campus_tok, &decline).await;
    assert_eq!(res.ok(), &json!({"status": "DECLINED", "event_connection_created": false}));
    assert_eq!(res.general(), Some("Collaboration declined successfully."));
    let reason = column(&t.pool, "company_collaboration", "rejection_reason", &to_campus).await;
    assert_eq!(reason.as_deref(), Some("Exams this month"));
    assert_eq!(
        told(&t.pool, crew.id(OWNER), "Collaboration Declined").await,
        [format!("\"{m} to campus\" was declined.")]
    );

    let claim = json!({"target_type": "CAMPUS", "target_org_id": col});
    coded(&t.json("POST", &answer(&open), campus_tok, &json!({})).await, 403, refusal);
    coded(&t.json("POST", &answer(&open), ig_tok, &claim).await, 403, refusal);
    let mut no = claim.clone();
    no["accept"] = json!(false);
    let res = t.json("POST", &answer(&open), campus_tok, &no).await;
    res.assert_bad("Open collaboration posts cannot be declined. Simply do not claim it.");
    let res = t.json("POST", &answer(&open), campus_tok, &claim).await;
    assert_eq!(res.ok(), &json!({"status": "ACCEPTED", "event_connection_created": true}));
    assert_eq!(column(&t.pool, "company_collaboration", "target_org_id", &open).await, Some(col.clone()));
    let res = t.get(&format!("{path}?search={m}%20open"), tok).await;
    assert_eq!(res.ok()["data"][0]["responded_by_name"], "Throwaway");
    assert!(res.ok()["data"][0]["responded_at"].as_str().unwrap().ends_with('Z'));
    coded(&t.json("POST", &answer("missing"), campus_tok, &json!({})).await, 404, "Collaboration not found.");

    crew.drop(&t.pool).await;
    cleanup(&t.pool, &m).await;
    drop_role(&t.pool, &title).await;
    drop_ig(&t.pool, &group).await;
    drop_org(&t.pool, &col).await;
}
