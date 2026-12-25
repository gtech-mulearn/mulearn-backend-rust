//! Saved event and task templates: every company actor reads them, the
//! owner or a co-admin saves and deletes them, and bad fields are DRF field
//! errors (W4-COM-19).

use companies::actor::MENTOR_INACTIVE;
use companies::staff::NO_PROFILE;
use companies::templates::{DELETE, SAVE};
use serde_json::{Value, json};

use super::kit::general;
use super::{C, Crew, anonymous, coded, company, done, fields, link, mark, mentor};
use crate::common::{TestApp, adding_accounts};

const OWNER: usize = 0;
const CO: usize = 1;
const MENTOR: usize = 2;
const IDLE: usize = 3;
const STRANGER: usize = 4;
const RIVAL: usize = 5;

#[tokio::test]
async fn event_templates_are_read_by_staff_and_kept_by_managers() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "tpe", 6).await;
    let u = &crew.users;
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &mark("tpe")).await;
    company(&t.pool, &u[RIVAL], "verified", &mark("tpe")).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[MENTOR], &org, true).await;
    mentor(&t.pool, &u[IDLE], &org, false).await;
    let path = format!("{C}/events/templates/");
    let tok = Some(crew.tok(OWNER));
    let full = json!({"title": "Demo day", "description": "Show the build", "event_type": "Workshop",
                      "default_duration_minutes": "90"});

    for who in [MENTOR, IDLE, STRANGER] {
        coded(&t.json("POST", &path, Some(crew.tok(who)), &full).await, 403, SAVE);
    }
    for body in [json!({}), json!({"title": ""}), json!({"title": null})] {
        t.json("POST", &path, tok, &body).await.assert_bad("title is required.");
    }
    let res = t
        .json(
            "POST",
            &path,
            tok,
            &json!({"title": "t".repeat(201), "event_type": "e".repeat(51), "default_duration_minutes": 0}),
        )
        .await;
    fields(
        &res,
        json!({
            "title": ["Ensure this field has no more than 200 characters."],
            "event_type": ["Ensure this field has no more than 50 characters."],
            "default_duration_minutes": ["Ensure this value is greater than or equal to 1."],
        }),
    );
    let res = t.json("POST", &path, tok, &json!({"title": "x", "default_duration_minutes": "long"})).await;
    fields(&res, json!({"default_duration_minutes": ["A valid integer is required."]}));

    let res = t.json("POST", &path, tok, &full).await;
    assert_eq!(res.general(), Some("Event template saved successfully."));
    let first = res.ok()["id"].as_str().unwrap().to_owned();
    let res =
        t.json("POST", &path, Some(crew.tok(CO)), &json!({"title": "Bare", "default_duration_minutes": ""})).await;
    let bare = res.ok()["id"].as_str().unwrap().to_owned();

    for who in [OWNER, CO, MENTOR] {
        let res = t.get(&path, Some(crew.tok(who))).await;
        assert_eq!(
            res.ok()["data"],
            json!([
                {"id": bare, "title": "Bare", "description": null, "event_type": null, "default_duration_minutes": null},
                {"id": first, "title": "Demo day", "description": "Show the build", "event_type": "Workshop",
                 "default_duration_minutes": 90},
            ])
        );
    }
    coded(&t.get(&path, Some(crew.tok(IDLE))).await, 403, MENTOR_INACTIVE);
    coded(&t.get(&path, Some(crew.tok(STRANGER))).await, 403, NO_PROFILE);
    assert_eq!(t.get(&path, Some(crew.tok(RIVAL))).await.ok()["data"], json!([]));
    anonymous(&t.get(&path, None).await);

    let one = format!("{path}{first}/");
    for who in [MENTOR, STRANGER] {
        coded(&t.json("DELETE", &one, Some(crew.tok(who)), &json!({})).await, 403, DELETE);
    }
    coded(&t.json("DELETE", &one, Some(crew.tok(RIVAL)), &json!({})).await, 404, "Template not found.");
    done(&t.json("DELETE", &one, Some(crew.tok(CO)), &json!({})).await, "Event template deleted successfully.");
    coded(&t.json("DELETE", &one, tok, &json!({})).await, 404, "Template not found.");
    let ids: Vec<Value> =
        t.get(&path, tok).await.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, [json!(bare)]);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn task_templates_check_their_karma_and_type() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "tpt", 6).await;
    let u = &crew.users;
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &mark("tpt")).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[MENTOR], &org, true).await;
    let path = format!("{C}/tasks/templates/");
    let tok = Some(crew.tok(OWNER));
    let kind = general(&t.pool).await;

    coded(&t.json("POST", &path, Some(crew.tok(MENTOR)), &json!({"title": "x"})).await, 403, SAVE);
    t.json("POST", &path, tok, &json!({"karma": 5})).await.assert_bad("title is required.");
    let res = t
        .json(
            "POST",
            &path,
            tok,
            &json!({"title": "t".repeat(76), "hashtag_prefix": "#".repeat(76), "karma": 0, "type_id": "missing"}),
        )
        .await;
    fields(
        &res,
        json!({
            "title": ["Ensure this field has no more than 75 characters."],
            "hashtag_prefix": ["Ensure this field has no more than 75 characters."],
            "karma": ["Ensure this value is greater than or equal to 1."],
            "type_id": ["Invalid pk \"missing\" - object does not exist."],
        }),
    );
    let res = t.json("POST", &path, tok, &json!({"title": "x", "karma": 2_147_483_648_i64})).await;
    fields(&res, json!({"karma": ["Ensure this value is less than or equal to 2147483647."]}));

    let body = json!({"title": "Write a post", "hashtag_prefix": "#acme", "description": "Blog it", "karma": "25",
                      "type_id": kind});
    let res = t.json("POST", &path, Some(crew.tok(CO)), &body).await;
    assert_eq!(res.general(), Some("Task template saved successfully."));
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    let res = t.json("POST", &path, tok, &json!({"title": "Plain", "type_id": null})).await;
    let plain = res.ok()["id"].as_str().unwrap().to_owned();

    let res = t.get(&path, Some(crew.tok(MENTOR))).await;
    assert_eq!(
        res.ok()["data"],
        json!([
            {"id": plain, "title": "Plain", "hashtag_prefix": null, "description": null, "karma": null,
             "type_id": null, "type_title": null},
            {"id": id, "title": "Write a post", "hashtag_prefix": "#acme", "description": "Blog it", "karma": 25,
             "type_id": kind, "type_title": "General"},
        ])
    );
    coded(&t.get(&path, Some(crew.tok(STRANGER))).await, 403, NO_PROFILE);
    let one = format!("{path}{id}/");
    coded(&t.json("DELETE", &one, Some(crew.tok(MENTOR)), &json!({})).await, 403, DELETE);
    done(&t.json("DELETE", &one, tok, &json!({})).await, "Task template deleted successfully.");
    coded(&t.json("DELETE", &one, tok, &json!({})).await, 404, "Template not found.");
    crew.drop(&t.pool).await;
}
