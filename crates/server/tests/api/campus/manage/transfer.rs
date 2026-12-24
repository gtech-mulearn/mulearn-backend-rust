//! `transfer-lead-role/`, `transfer-enabler-role/` and `transfer-ig-role/`: Django's checks and texts, the
//! target a current member whose campus is the college, a pending link verified again (W3-CMP-17), only the
//! college's own holder replaced and two holders refused (see the confidential list), the row locks, an
//! audit row, and the Discord update after commit (W3-CMP-7).

use axum::http::StatusCode;
use campus::manage::chapter::NO_CHAPTER;
use campus::manage::grant::ambiguous;
use campus::manage::{HAS_ROLE, MISSING, NO_USER, NOT_IN_COLLEGE};
use platform::permission::role::{CAMPUS_LEAD, LEAD_ENABLER};
use serde_json::json;

use super::{at, audits, holds, links};
use crate::campus::{Link, World};
use crate::common::{TestApp, at_once};

const LEAD: &str = "transfer-lead-role/";
const ENABLER: &str = "transfer-enabler-role/";

#[tokio::test]
async fn the_campus_lead_hands_the_lead_to_a_current_member_only() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mtl").await;
    let college = w.lone_college("c", "W3MTL").await;
    let elsewhere = w.lone_college("e", "W3MTE").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    let next = w.member("Next", &college).await;
    let alumnus = w.member("Alumnus", &college).await;
    w.alumnus(&alumnus, &college).await;
    let moved = w.member("Moved", &college).await;
    w.moved(&moved, &elsewhere, w.ago(1)).await;
    let pending = w.person("Pending").await;
    w.link(&pending, &college, false, w.ago(1)).await;
    let gone = w.member("Gone", &college).await;
    w.suspend(&gone).await;
    let post = |muid: &str| json!({ "new_lead_muid": muid });
    t.json("POST", &at(LEAD), Some(&tok), &json!({"new_lead_muid": null})).await.assert_bad(MISSING);
    t.json("POST", &at(LEAD), Some(&tok), &post("rs-tmp-w3zd-nobody")).await.assert_bad(NO_USER);
    t.json("POST", &at(LEAD), Some(&tok), &post(&gone.muid)).await.assert_bad(NO_USER);
    for f in [&alumnus, &moved, &pending] {
        t.json("POST", &at(LEAD), Some(&tok), &post(&f.muid)).await.assert_bad(NOT_IN_COLLEGE);
    }
    t.json("POST", &at(LEAD), Some(&tok), &post(&lead.muid)).await.assert_bad(HAS_ROLE);
    // A newer link that nobody verified does not move the campus.
    w.link(&next, &elsewhere, false, w.ago(1)).await;
    let res = t.json("POST", &at(LEAD), Some(&tok), &post(&next.muid)).await;
    assert_eq!(res.ok(), &json!({}));
    assert_eq!(res.general(), Some("Assigned new Campus Lead successfully"));
    assert!(!holds(&t.pool, &lead, CAMPUS_LEAD).await && holds(&t.pool, &next, CAMPUS_LEAD).await);
    t.upstream.wait_for_hook(&format!("user-role<|=|>update<|=|>{}", next.id)).await;
    t.upstream.wait_for_hook(&format!("user-role<|=|>update<|=|>{}", lead.id)).await;
    let rows = audits(&t.pool, "CAMPUS_LEAD_TRANSFER", &lead).await;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].subject.as_deref(), rows[0].entity_name.as_str()), (Some(next.id.as_str()), "user_role_link"));
    assert_eq!(rows[0].entity_id, links(&t.pool, &next, CAMPUS_LEAD).await[0]);
    assert_eq!(rows[0].old["holders"], json!([lead.id]));
    assert_eq!(rows[0].new, json!({"role": CAMPUS_LEAD, "holder": next.id, "college": college}));
    // The old lead's cached roles were dropped: they are no longer campus staff.
    let res = t.get(&at("execom/"), Some(&tok)).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    w.done().await;
}

#[tokio::test]
async fn a_pending_link_is_verified_again_and_a_held_one_refused() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mtp").await;
    let college = w.lone_college("c", "W3MTP").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    let asked = w.member("Asked", &college).await;
    w.role(&asked, LEAD_ENABLER, Link::Pending, w.ago(2)).await;
    let before = links(&t.pool, &asked, LEAD_ENABLER).await;
    let res = t.json("POST", &at(ENABLER), Some(&tok), &json!({"new_enabler_muid": asked.muid})).await;
    assert_eq!(res.general(), Some("Assigned new Enabler Lead successfully"), "{}", res.json);
    assert_eq!(links(&t.pool, &asked, LEAD_ENABLER).await, before, "the same link, verified");
    assert!(holds(&t.pool, &asked, LEAD_ENABLER).await);
    let res = t.json("POST", &at(ENABLER), Some(&tok), &json!({"new_enabler_muid": asked.muid})).await;
    res.assert_bad(HAS_ROLE);
    let res = t.json("POST", &at(ENABLER), Some(&tok), &json!({"new_enabler_muid": lead.muid})).await;
    res.assert_bad(HAS_ROLE);
    w.done().await;
}

#[tokio::test]
async fn only_the_colleges_own_holder_is_replaced_and_two_are_refused() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mto").await;
    let college = w.lone_college("c", "W3MTO").await;
    let elsewhere = w.lone_college("e", "W3MTX").await;
    let (_, tok) = w.campus_lead("Lead", &college).await;
    let (here, _) = w.office("Here", &college, LEAD_ENABLER).await;
    // Once of this college, now of another: their Lead Enabler role is the other college's.
    let (there, _) = w.office("There", &college, LEAD_ENABLER).await;
    w.moved(&there, &elsewhere, w.ago(1)).await;
    let next = w.member("Next", &college).await;
    let res = t.json("POST", &at(ENABLER), Some(&tok), &json!({"new_enabler_muid": next.muid})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    assert!(!holds(&t.pool, &here, LEAD_ENABLER).await);
    assert!(holds(&t.pool, &there, LEAD_ENABLER).await, "another college's holder keeps the role");
    assert!(holds(&t.pool, &next, LEAD_ENABLER).await);
    let (second, _) = w.office("Second", &college, LEAD_ENABLER).await;
    let last = w.member("Last", &college).await;
    let res = t.json("POST", &at(ENABLER), Some(&tok), &json!({"new_enabler_muid": last.muid})).await;
    res.assert_bad(&ambiguous(LEAD_ENABLER));
    assert!(holds(&t.pool, &next, LEAD_ENABLER).await && holds(&t.pool, &second, LEAD_ENABLER).await);
    assert!(!holds(&t.pool, &last, LEAD_ENABLER).await, "nothing changed");
    w.done().await;
}

#[tokio::test]
async fn transfers_lock_the_accounts_and_hand_the_lead_over_once() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mtc").await;
    let college = w.lone_college("c", "W3MTC").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    let (a, b) = (w.member("A", &college).await, w.member("B", &college).await);
    let res = t.gone_once_locked(&a.id, "POST", &at(LEAD), Some(&tok), &json!({"new_lead_muid": a.muid})).await;
    res.assert_bad(NO_USER);
    let requests =
        vec![(tok.clone(), json!({"new_lead_muid": a.muid})), (tok.clone(), json!({"new_lead_muid": b.muid}))];
    let mut statuses = at_once(&t, "POST", &at(LEAD), requests).await;
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::FORBIDDEN]);
    let (ha, hb) = (holds(&t.pool, &a, CAMPUS_LEAD).await, holds(&t.pool, &b, CAMPUS_LEAD).await);
    assert!(ha != hb, "one new lead");
    assert!(!holds(&t.pool, &lead, CAMPUS_LEAD).await);
    let (new_lead, other) = if ha { (&a, &b) } else { (&b, &a) };
    let new_tok = crate::common::token(new_lead);
    let res =
        t.waits_for_user(&other.id, "POST", &at(LEAD), Some(&new_tok), &json!({"new_lead_muid": other.muid})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    w.done().await;
}

#[tokio::test]
async fn an_ig_lead_seat_moves_on_an_active_chapter_of_the_college() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mti").await;
    let college = w.lone_college("c", "W3MTI").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    let (ig, gone) =
        (w.ig("g", "W3ZD Seat Group", "ZW3S", "coder").await, w.ig("h", "W3ZD Gone Group", "ZW3G", "coder").await);
    let seat = "ZW3S CampusIGLead";
    let (old, _) = w.office("Old", &college, seat).await;
    w.chapter("ch", &college, &ig, Some(&old), true, w.ago(10)).await;
    w.chapter("cg", &college, &gone, None, false, w.ago(10)).await;
    let next = w.member("Next", &college).await;
    assert_eq!(t.get(&at("transfer-ig-role/"), Some(&tok)).await.ok(), &json!({"ig_list": ["ZW3S"]}));
    let body = |code: &str| json!({"new_ig_muid": next.muid, "ig_code": code});
    t.json("POST", &at("transfer-ig-role/"), Some(&tok), &json!({"new_ig_muid": next.muid})).await.assert_bad(MISSING);
    t.json("POST", &at("transfer-ig-role/"), Some(&tok), &body("ZW3G")).await.assert_bad(NO_CHAPTER);
    let res = t.json("POST", &at("transfer-ig-role/"), Some(&tok), &body("zw3s")).await;
    assert_eq!(res.general(), Some("Assigned new IG Campus Lead successfully"), "{}", res.json);
    assert!(holds(&t.pool, &next, seat).await && !holds(&t.pool, &old, seat).await);
    let chapter_lead: Option<String> = sqlx::query_scalar("SELECT lead_id FROM campus_ig_chapter WHERE id = ?")
        .bind(w.id("ch"))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(chapter_lead.as_deref(), Some(next.id.as_str()));
    let rows = audits(&t.pool, "CAMPUS_LEAD_TRANSFER", &lead).await;
    assert_eq!((rows.len(), rows[0].ig.as_deref()), (1, Some(ig.as_str())));
    assert_eq!(rows[0].old["holders"], json!([old.id]));
    t.upstream.wait_for_hook(&format!("user-role<|=|>update<|=|>{}", old.id)).await;
    t.json("POST", &at("transfer-ig-role/"), Some(&tok), &body("ZW3S")).await.assert_bad(HAS_ROLE);
    w.done().await;
}
