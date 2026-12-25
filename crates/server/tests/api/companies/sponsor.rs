//! IG sponsorship: a company asks, Admins review (the owner hears either
//! way, W4-COM-35), and the sponsor reads its group's activity (deleted
//! tasks and sessions left out, W4-COM-36).

use axum::http::StatusCode;
use companies::staff::MANAGERS;
use serde_json::json;
use sqlx::MySqlPool;

use super::kit::{drop_ig, ig, learner, log, session, task, told};
use super::{Crew, coded, column, company, done, fields, link, mark, mentor};
use crate::common::{TestApp, adding_accounts, admin, token};

const OWNER: usize = 0;
const CO: usize = 1;
const MENTOR: usize = 2;
const STRANGER: usize = 3;
const RIVAL: usize = 4;
const A: usize = 5;
const B: usize = 6;

const S: &str = "dashboard/company/ig-sponsorship";

/// The group's `(sponsor_company_id, sponsor_status)`.
async fn state(pool: &MySqlPool, ig: &str) -> (Option<String>, Option<String>) {
    sqlx::query_as("SELECT sponsor_company_id, sponsor_status FROM interest_group WHERE id = ?")
        .bind(ig)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn companies_ask_to_sponsor_and_admins_review() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "spr", 5).await;
    let u = &crew.users;
    let name = mark("spr");
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &name).await;
    company(&t.pool, &u[RIVAL], "verified", &mark("spr")).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[MENTOR], &org, true).await;
    let group_name = mark("ig");
    let group = ig(&t.pool, &u[OWNER], &group_name).await;
    let boss = admin(&t.pool).await;
    let boss_tok = token(&boss);
    let ask = |id: &str| format!("{S}/{id}/");

    for who in [MENTOR, STRANGER] {
        coded(&t.json("POST", &ask(&group), Some(crew.tok(who)), &json!({})).await, 403, MANAGERS);
    }
    let tok = Some(crew.tok(OWNER));
    coded(&t.json("POST", &ask("missing"), tok, &json!({})).await, 404, "Interest Group not found.");
    let res = t.json("POST", &ask(&group), Some(crew.tok(CO)), &json!({})).await;
    done(&res, "Sponsorship request submitted. Awaiting admin approval.");
    assert_eq!(state(&t.pool, &group).await, (Some(cid.clone()), Some("pending".into())));
    let heard = told(&t.pool, &boss.id, "New IG Sponsorship Request").await;
    assert!(
        heard.contains(&format!("{name} has requested to sponsor the '{group_name}' Interest Group.")),
        "{heard:?}"
    );
    let res = t.json("POST", &ask(&group), Some(crew.tok(RIVAL)), &json!({})).await;
    res.assert_bad("This Interest Group already has a pending sponsorship request from another company.");
    done(
        &t.json("POST", &ask(&group), tok, &json!({})).await,
        "Sponsorship request submitted. Awaiting admin approval.",
    );

    let queue = format!("{S}/pending/");
    assert_eq!(t.get(&queue, tok).await.status, StatusCode::FORBIDDEN);
    let res = t.get(&queue, Some(&boss_tok)).await;
    let row = res.ok().as_array().unwrap().iter().find(|r| r["ig_id"] == group.as_str()).cloned().unwrap();
    assert_eq!(
        row,
        json!({"ig_id": group, "ig_name": group_name, "company_id": cid, "company_name": name,
               "requested_at": row["requested_at"]})
    );
    assert!(row["requested_at"].as_str().unwrap().ends_with('Z'), "{row}");

    let review = |id: &str| format!("{S}/{id}/review/");
    let res = t.json("PATCH", &review(&group), tok, &json!({"approve": true})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    let res = t.json("PATCH", &review(&group), Some(&boss_tok), &json!({"approve": "no"})).await;
    fields(&res, json!({"approve": ["Must be a valid boolean."]}));
    let res = t.json("PATCH", &review(&group), Some(&boss_tok), &json!({"approve": true})).await;
    done(&res, "IG sponsorship approved successfully.");
    assert_eq!(state(&t.pool, &group).await, (Some(cid.clone()), Some("approved".into())));
    let heard = told(&t.pool, crew.id(OWNER), "IG Sponsorship Approved").await;
    assert_eq!(heard, [format!("Your sponsorship request for '{group_name}' was approved.")]);
    let res = t.json("PATCH", &review(&group), Some(&boss_tok), &json!({})).await;
    coded(&res, 404, "No pending sponsorship request found for this Interest Group.");
    t.json("POST", &ask(&group), tok, &json!({}))
        .await
        .assert_bad("This Interest Group is already sponsored by your company.");
    let res = t.json("POST", &ask(&group), Some(crew.tok(RIVAL)), &json!({})).await;
    res.assert_bad("This Interest Group is already sponsored by another company.");

    let other_name = mark("ig");
    let other = ig(&t.pool, &u[OWNER], &other_name).await;
    let res = t.json("POST", &ask(&other), Some(crew.tok(RIVAL)), &json!({})).await;
    done(&res, "Sponsorship request submitted. Awaiting admin approval.");
    let res = t.json("PATCH", &review(&other), Some(&boss_tok), &json!({"approve": false})).await;
    done(&res, "IG sponsorship rejected successfully.");
    assert_eq!(state(&t.pool, &other).await, (None, Some("rejected".into())));
    let heard = told(&t.pool, crew.id(RIVAL), "IG Sponsorship Rejected").await;
    assert_eq!(heard, [format!("Your sponsorship request for '{other_name}' was rejected.")]);
    done(
        &t.json("POST", &ask(&other), tok, &json!({})).await,
        "Sponsorship request submitted. Awaiting admin approval.",
    );
    assert_eq!(column(&t.pool, "interest_group", "sponsor_company_id", &other).await, Some(cid.clone()));

    sqlx::query("DELETE FROM notification WHERE user_id = ? AND title = 'New IG Sponsorship Request'")
        .bind(&boss.id)
        .execute(&t.pool)
        .await
        .unwrap();
    crew.drop(&t.pool).await;
    drop_ig(&t.pool, &group).await;
    drop_ig(&t.pool, &other).await;
}

#[tokio::test]
async fn sponsors_read_their_groups_activity() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "spm", 7).await;
    let u = &crew.users;
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &mark("spm")).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[MENTOR], &org, true).await;
    let group_name = mark("ig");
    let group = ig(&t.pool, &u[OWNER], &group_name).await;
    let plain = ig(&t.pool, &u[OWNER], &mark("ig")).await;
    sqlx::query("UPDATE interest_group SET sponsor_company_id = ?, sponsor_status = 'approved' WHERE id = ?")
        .bind(&cid)
        .bind(&group)
        .execute(&t.pool)
        .await
        .unwrap();
    for who in [A, B, STRANGER] {
        learner(&t.pool, &u[who], &group).await;
    }
    sqlx::query(
        "UPDATE user_ig_link SET created_at = UTC_TIMESTAMP() - INTERVAL 60 DAY WHERE user_id = ? AND ig_id = ?",
    )
    .bind(crew.id(STRANGER))
    .bind(&group)
    .execute(&t.pool)
    .await
    .unwrap();
    let live = task(&t.pool, &cid, &u[OWNER], "approved", Some(&group)).await;
    let gone = task(&t.pool, &cid, &u[OWNER], "approved", Some(&group)).await;
    sqlx::query("UPDATE task_list SET is_deleted = 1 WHERE id = ?").bind(&gone).execute(&t.pool).await.unwrap();
    task(&t.pool, &cid, &u[OWNER], "pending", Some(&group)).await;
    log(&t.pool, &live, &u[A], 10, true).await;
    log(&t.pool, &live, &u[B], 10, false).await;
    session(&t.pool, &group, &u[OWNER], -1, false).await;
    session(&t.pool, &group, &u[OWNER], -2, true).await;
    session(&t.pool, &group, &u[OWNER], -40, false).await;

    let path = format!("{S}/{group}/metrics/");
    for who in [MENTOR, STRANGER] {
        coded(&t.get(&path, Some(crew.tok(who))).await, 403, MANAGERS);
    }
    let res = t.get(&path, Some(crew.tok(CO))).await;
    assert_eq!(
        res.ok(),
        &json!({
            "ig_id": group, "ig_name": group_name,
            "membership": {"total_members": 3, "new_members_last_30_days": 2},
            "activity_level": {"active_tasks": 1, "task_completions_last_30_days": 1, "sessions_last_30_days": 1},
        })
    );
    let refusal = "This Interest Group is not sponsored by your company.";
    coded(&t.get(&format!("{S}/{plain}/metrics/"), Some(crew.tok(OWNER))).await, 404, refusal);
    sqlx::query("UPDATE interest_group SET sponsor_status = 'pending' WHERE id = ?")
        .bind(&group)
        .execute(&t.pool)
        .await
        .unwrap();
    coded(&t.get(&path, Some(crew.tok(OWNER))).await, 404, refusal);

    drop_ig(&t.pool, &group).await;
    drop_ig(&t.pool, &plain).await;
    crew.drop(&t.pool).await;
}
