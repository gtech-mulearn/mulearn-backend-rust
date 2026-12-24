//! Group writes lock the rows of the people they link before the group's
//! row (ADR 0017, W2-IGA-63), and check the mentors once they hold them;
//! a people list names at most 100 people (W2-IGA-62).

use serde_json::json;

use super::edits::apply;
use super::writes::{MARK, id_of, leads, tidy};
use super::{IG, LONE, serial};
use crate::common::{TestApp, admin, json_request, pick, token};

const HELD: &str = "SELECT id FROM `user` WHERE id = ? FOR UPDATE";

#[tokio::test]
async fn group_writes_hold_the_people_they_link() {
    // It suspends a seeded account: counts of every account wait for it.
    let _accounts = crate::common::adding_accounts().await;
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (lead, mentor) = (pick(pool, LONE, 0).await, pick(pool, LONE, 1).await);
    tidy(pool, &[&lead, &mentor]).await;
    let tok = token(&admin);
    let crowd: Vec<String> = (0..101).map(|i| format!("w2g-nobody-{i}@x")).collect();
    let body = json!({"name": format!("{MARK}crowd"), "code": "WWA", "thinktank": crowd});
    t.json("POST", &format!("{IG}/"), Some(&tok), &body).await.assert_bad("At most 100 people in 'thinktank'");

    let body = json!({"name": format!("{MARK}locks"), "code": "WWG", "status": "active", "category": "coder",
                      "leads": [{"muid": lead.muid}]});
    t.gone_once_locked(&lead.id, "POST", &format!("{IG}/"), Some(&tok), &body).await.ok();
    let id = id_of(pool, "WWG").await;
    assert_eq!(leads(pool, "WWG").await, Vec::<String>::new(), "a lead gone meanwhile gets no role");
    let patch = format!("{IG}/get/{id}/");
    t.waits_for_user(&lead.id, "PATCH", &patch, Some(&tok), &json!({"leads": [{"muid": lead.muid}]})).await.ok();
    assert_eq!(leads(pool, "WWG").await, std::slice::from_ref(&lead.id));

    let application = apply(pool, &mentor, &admin, "APPROVED").await;
    let set = |status: &'static str| {
        let application = application.clone();
        async move {
            sqlx::query("UPDATE mentor_application SET status = ? WHERE id = ?")
                .bind(status)
                .bind(&application)
                .execute(pool)
                .await
                .unwrap();
        }
    };
    let refused = format!("Not approved mentors in 'mentors': ['{}']", mentor.muid);
    let mentors = json!({"mentors": [{"muid": mentor.muid}]});
    let req = json_request("PATCH", &patch, Some(&tok), &mentors);
    t.behind_rows(HELD, &mentor.id, req, set("REJECTED")).await.assert_bad(&refused);
    set("APPROVED").await;
    let mut body = json!({"name": format!("{MARK}locks two"), "code": "WWE", "category": "coder"});
    body["mentors"] = mentors["mentors"].clone();
    let req = json_request("POST", &format!("{IG}/"), Some(&tok), &body);
    t.behind_rows(HELD, &mentor.id, req, set("REJECTED")).await.assert_bad(&refused);
    tidy(pool, &[&lead, &mentor]).await;
}
