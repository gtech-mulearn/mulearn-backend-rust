//! Learner feedback on a company (`feedback/`), the company's list of it,
//! the impact report and its publish switch.

use axum::http::StatusCode;
use companies::actor::MENTOR_INACTIVE;
use companies::staff::{MANAGERS, NOT_FOUND};
use serde_json::{Value, json};

use super::kit::{log, task};
use super::{C, Crew, anonymous, application, coded, column, company, done, fields, job, link, mark, mentor};
use crate::common::{TestApp, adding_accounts};

const OWNER: usize = 0;
const CO: usize = 1;
const MENTOR: usize = 2;
const IDLE: usize = 3;
const STRANGER: usize = 4;
const A: usize = 5;
const B: usize = 6;

fn rate(kind: &str, entity: &str, rating: &Value, comment: &str) -> Value {
    json!({"interaction_type": kind, "entity_id": entity, "rating": rating, "comment": comment})
}

#[tokio::test]
async fn learners_rate_finished_interactions_once() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "fbk", 7).await;
    let u = &crew.users;
    let (cid, _) = company(&t.pool, &u[OWNER], "verified", &mark("fbk")).await;
    let gig = job(&t.pool, &cid, &u[OWNER], "Active", "Rated job").await;
    application(&t.pool, &gig, &u[A], "Selected").await;
    application(&t.pool, &gig, &u[B], "Pending").await;
    let work = task(&t.pool, &cid, &u[OWNER], "approved", None).await;
    let path = format!("{C}/feedback/");
    let (a, b) = (Some(crew.tok(A)), Some(crew.tok(B)));
    let post = |tok, body: Value| {
        let t = &t;
        let path = &path;
        async move { t.json("POST", path, tok, &body).await }
    };

    for (body, text) in [
        (json!({}), "Invalid interaction_type."),
        (json!({"interaction_type": "job"}), "Invalid interaction_type."),
        (json!({"interaction_type": "JOB"}), "entity_id is required."),
        (json!({"interaction_type": "JOB", "entity_id": gig}), "rating must be an integer between 1 and 5."),
        (rate("JOB", &gig, &json!("4.5"), ""), "rating must be an integer between 1 and 5."),
        (rate("JOB", &gig, &json!(6), ""), "rating must be between 1 and 5."),
        (rate("JOB", &gig, &json!(0), ""), "rating must be between 1 and 5."),
        (
            rate("JOB", &gig, &json!(3), ""),
            "You can only give feedback after your application has reached a final outcome.",
        ),
    ] {
        post(b, body).await.assert_bad(text);
    }
    let res = post(a, rate("JOB", &gig, &json!(3), &"c".repeat(1001))).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert!(res.json["message"]["comment"].is_array(), "{}", res.json);
    for (kind, text) in [
        ("JOB", "Job not found."),
        ("TASK", "Company task not found."),
        ("EVENT", "Company event not found."),
        ("SESSION", "Completed company mentorship session not found."),
    ] {
        coded(&post(a, rate(kind, "missing", &json!(3), "")).await, 404, text);
    }

    done(&post(a, rate("JOB", &gig, &json!(3), "Fair process")).await, "Feedback submitted successfully.");
    post(a, rate("JOB", &gig, &json!(5), "Again"))
        .await
        .assert_bad("You have already submitted feedback for this interaction.");
    post(a, rate("TASK", &work, &json!(5), ""))
        .await
        .assert_bad("You can only give feedback on a task you've completed and had approved.");
    log(&t.pool, &work, &u[A], 10, true).await;
    done(&post(a, rate("TASK", &work, &json!(" 5 "), "Great task")).await, "Feedback submitted successfully.");
    anonymous(&post(None, rate("JOB", &gig, &json!(3), "")).await);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn the_company_lists_its_feedback_and_publishes_its_report() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "fbl", 7).await;
    let u = &crew.users;
    let name = mark("fbl");
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &name).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[MENTOR], &org, true).await;
    mentor(&t.pool, &u[IDLE], &org, false).await;
    let gig = job(&t.pool, &cid, &u[OWNER], "Active", "Listed job").await;
    application(&t.pool, &gig, &u[A], "Selected").await;
    application(&t.pool, &gig, &u[B], "Pending").await;
    let work = task(&t.pool, &cid, &u[OWNER], "approved", None).await;
    log(&t.pool, &work, &u[A], 10, true).await;
    let a = Some(crew.tok(A));
    let res = t.json("POST", &format!("{C}/feedback/"), a, &rate("JOB", &gig, &json!(3), "Slow replies")).await;
    done(&res, "Feedback submitted successfully.");
    let res = t.json("POST", &format!("{C}/feedback/"), a, &rate("TASK", &work, &json!(5), "Great task")).await;
    done(&res, "Feedback submitted successfully.");

    let list = format!("{C}/feedback/list/");
    for who in [OWNER, CO, MENTOR] {
        let res = t.get(&list, Some(crew.tok(who))).await;
        let body = res.ok();
        assert_eq!(body["pagination"]["count"], 2, "{body}");
        let first = &body["data"][1];
        assert_eq!(first["interaction_type"], "JOB");
        assert_eq!(first["entity_id"], gig);
        assert_eq!(first["submitted_by_name"], "Throwaway");
        assert_eq!(first["rating"], 3);
        assert_eq!(first["comment"], "Slow replies");
        assert!(first["created_at"].as_str().unwrap().ends_with('Z'), "{first}");
        let keys: Vec<&String> = first.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            ["id", "interaction_type", "entity_id", "submitted_by_name", "rating", "comment", "created_at"]
        );
    }
    let tok = Some(crew.tok(OWNER));
    let ratings = |q: &str| {
        let t = &t;
        let path = format!("{list}?{q}");
        async move {
            let res = t.get(&path, tok).await;
            res.ok()["data"].as_array().unwrap().iter().map(|f| f["rating"].as_i64().unwrap()).collect::<Vec<_>>()
        }
    };
    assert_eq!(ratings("interaction_type=TASK").await, [5]);
    assert_eq!(ratings("search=slow").await, [3]);
    assert_eq!(ratings("sortBy=rating").await, [3, 5]);
    assert_eq!(ratings("sortBy=-rating").await, [5, 3]);
    coded(&t.get(&list, Some(crew.tok(STRANGER))).await, 404, NOT_FOUND);
    coded(&t.get(&list, Some(crew.tok(IDLE))).await, 403, MENTOR_INACTIVE);

    let res = t.get(&format!("{C}/impact-report/"), Some(crew.tok(MENTOR))).await;
    assert_eq!(
        res.ok(),
        &json!({
            "company": {"id": cid, "name": name},
            "reach": {"total_learners_touched": 2, "job_applicants": 2, "task_completers": 1, "event_attendees": 0,
                      "session_mentees": 0},
            "quality_signal": {"average_rating": 4.0, "total_ratings": 2, "feedback_average_rating": 4.0,
                               "feedback_count": 2, "session_average_rating": null, "session_rating_count": 0},
            "outcome_signal": {"hires": 1, "karma_distributed": 10},
        })
    );
    coded(&t.get(&format!("{C}/impact-report/"), Some(crew.tok(IDLE))).await, 403, MENTOR_INACTIVE);

    let publish = format!("{C}/impact-report/publish/");
    for who in [MENTOR, IDLE, STRANGER] {
        coded(&t.json("PATCH", &publish, Some(crew.tok(who)), &json!({"publish": true})).await, 403, MANAGERS);
    }
    let res = t.json("PATCH", &publish, Some(crew.tok(CO)), &json!({"publish": false})).await;
    done(&res, "Impact report unpublished on your public profile.");
    assert_eq!(column(&t.pool, "company", "publish_impact_report", &cid).await.as_deref(), Some("0"));
    let res = t.json("PATCH", &publish, tok, &json!({"publish": "false"})).await;
    fields(&res, json!({"publish": ["Must be a valid boolean."]}));
    done(&t.json("PATCH", &publish, tok, &json!({})).await, "Impact report published on your public profile.");
    assert_eq!(column(&t.pool, "company", "publish_impact_report", &cid).await.as_deref(), Some("1"));
    crew.drop(&t.pool).await;
}
