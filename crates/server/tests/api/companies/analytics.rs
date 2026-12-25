//! The analytics routes on known fixtures: gig and task figures, the
//! talent pool and its insights (narrowed to a fresh interest group), the
//! home summary, and the campus breakdown and trend.

use axum::http::StatusCode;
use chrono::Datelike;
use companies::actor::MENTOR_INACTIVE;
use companies::staff::NOT_FOUND;
use serde_json::json;

use super::kit::{college, drop_ig, drop_org, ig, learner, log, member, public, task};
use super::{C, Crew, anonymous, application, coded, company, done, job, link, mark, mentor};
use crate::common::{TestApp, adding_accounts};

const OWNER: usize = 0;
const CO: usize = 1;
const IDLE: usize = 2;
const STRANGER: usize = 3;
const A: usize = 4;
const B: usize = 5;
const HIDDEN: usize = 6;

/// Sets a job's type, status and hourly rate.
async fn gig(pool: &sqlx::MySqlPool, id: &str, status: &str, rate: i64) {
    sqlx::query("UPDATE company_jobs SET job_type = 'Gig', status = ?, hourly_rate = ? WHERE id = ?")
        .bind(status)
        .bind(rate)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn gig_and_task_figures_count_the_companys_own_work() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "anw", 6).await;
    let u = &crew.users;
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &mark("anw")).await;
    link(&t.pool, &cid, &u[CO], &u[OWNER], "Accepted").await;
    mentor(&t.pool, &u[IDLE], &org, false).await;
    let open = job(&t.pool, &cid, &u[OWNER], "Active", "Open gig").await;
    gig(&t.pool, &open, "Active", 100).await;
    let shut = job(&t.pool, &cid, &u[OWNER], "Closed", "Shut gig").await;
    gig(&t.pool, &shut, "Closed", 200).await;
    let remote = job(&t.pool, &cid, &u[OWNER], "Active", "Remote job").await;
    application(&t.pool, &open, &u[A], "Selected").await;
    application(&t.pool, &open, &u[B], "Rejected").await;
    application(&t.pool, &shut, &u[A], "Pending").await;
    application(&t.pool, &remote, &u[B], "Selected").await;

    let res = t.get(&format!("{C}/analytics/gigs/"), Some(crew.tok(CO))).await;
    assert_eq!(
        res.ok(),
        &json!({
            "total_gigs_posted": 2, "active_gigs": 1, "closed_gigs": 1, "average_hourly_rate": 150.0,
            "application_funnel": {"Total": 3, "Pending": 1, "In-Review": 0, "Shortlisted": 0, "Interview": 0,
                                   "Selected": 1, "Rejected": 1},
            "conversion_rate": "33.33%",
        })
    );

    let approved = task(&t.pool, &cid, &u[OWNER], "approved", None).await;
    task(&t.pool, &cid, &u[OWNER], "pending", None).await;
    task(&t.pool, &cid, &u[OWNER], "draft", None).await;
    log(&t.pool, &approved, &u[A], 10, true).await;
    log(&t.pool, &approved, &u[B], 10, false).await;
    let rate = json!({"interaction_type": "TASK", "entity_id": approved, "rating": 4, "comment": "Clear brief"});
    done(
        &t.json("POST", &format!("{C}/feedback/"), Some(crew.tok(A)), &rate).await,
        "Feedback submitted successfully.",
    );

    let res = t.get(&format!("{C}/analytics/tasks/"), Some(crew.tok(OWNER))).await;
    assert_eq!(
        res.ok(),
        &json!({
            "total_tasks_submitted": 2,
            "approval_funnel": {"Total": 2, "approved": 1, "pending": 1, "rejected": 0, "changes_requested": 0},
            "total_completions": 1, "completion_rate": "100.00%", "karma_distributed": 10,
            "learner_satisfaction": {"average_rating": 4.0, "rating_count": 1},
        })
    );

    for path in ["analytics/gigs/", "analytics/tasks/", "talent-pool/analytics/", "analytics/campus/"] {
        let path = format!("{C}/{path}");
        coded(&t.get(&path, Some(crew.tok(STRANGER))).await, 404, NOT_FOUND);
        coded(&t.get(&path, Some(crew.tok(IDLE))).await, 403, MENTOR_INACTIVE);
        anonymous(&t.get(&path, None).await);
    }
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn the_talent_pool_counts_public_learners_of_the_asked_groups() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "anp", 7).await;
    let u = &crew.users;
    let name = mark("anp");
    let (cid, _) = company(&t.pool, &u[OWNER], "verified", &name).await;
    let group = ig(&t.pool, &u[OWNER], &mark("ig")).await;
    let campus = mark("college");
    let col = college(&t.pool, &u[OWNER], &campus).await;
    public(&t.pool, &u[A], 30).await;
    public(&t.pool, &u[B], 10).await;
    for who in [A, B, HIDDEN] {
        learner(&t.pool, &u[who], &group).await;
    }
    member(&t.pool, &u[A], &col, None).await;
    let tok = Some(crew.tok(OWNER));
    let q = format!("ig_ids={group}");

    let res = t.get(&format!("{C}/talent-pool/analytics/?{q}"), tok).await;
    assert_eq!(res.general(), Some("Talent pool analytics fetched successfully"));
    let pool = res.ok().clone();
    assert_eq!(pool["total_learners"], 2, "{pool}");
    let groups = json!([{"ig_id": group, "name": pool["top_interest_groups"][0]["name"], "learner_count": 2, "total_karma": 40}]);
    assert_eq!(pool["top_interest_groups"], groups);
    let levels = pool["level_distribution"].as_array().unwrap();
    assert!(levels.iter().all(|l| l["count"] == 0 && l["percentage"] == 0.0), "{pool}");
    let res = t.get(&format!("{C}/talent-pool/analytics/?{q}&karma_min=20"), tok).await;
    assert_eq!(res.ok()["total_learners"], 1);
    let res = t.get(&format!("{C}/talent-pool/analytics/?{q}&karma_max=x"), tok).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(res.json["message"]["error_code"], "INVALID_FILTER_VALUE", "{}", res.json);
    let res = t.get(&format!("{C}/talent-pool/analytics/?ig_ids=,"), tok).await;
    assert_eq!(res.ok()["total_learners"], 0);

    let res = t.get(&format!("{C}/talent-pool/insights/?{q}"), tok).await;
    let top = json!([{"college_id": col, "college_name": campus, "learner_count": 1}]);
    assert_eq!(res.ok(), &json!({"total_learners": 2, "top_skills": [], "top_colleges": top}));
    let res = t.get(&format!("{C}/talent-pool/insights/?{q}&export=CSV"), tok).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-type"], "text/csv");
    let want =
        format!("Total Learners,2\r\n\r\nTop Skills,Learner Count\r\n\r\nTop Colleges,Learner Count\r\n{campus},1\r\n");
    assert_eq!(std::str::from_utf8(&res.bytes).unwrap(), want);

    let res = t.get(&format!("{C}/home-summary/?{q}&period=7d"), tok).await;
    assert_eq!(res.general(), Some("Company dashboard summary fetched successfully"));
    let home = res.ok();
    assert_eq!(home["company"], json!({"id": cid, "name": name, "slug": name, "status": "verified", "logo": null}));
    assert_eq!(home["quick_stats"], json!({"jobs_posted": 0, "total_views": 0, "applications": 0, "hired": 0}));
    assert_eq!(
        home["stat_cards"][3],
        json!({"key": "hired", "label": "Hired", "value": 0, "delta": 0,
                                             "delta_type": "neutral", "period": "7d"})
    );
    assert_eq!(home["stat_cards"][1]["delta"], json!(null));
    assert_eq!(home["talent_pool"], pool);

    job(&t.pool, &cid, &u[OWNER], "Active", "Fresh job").await;
    let res = t.get(&format!("{C}/home-summary/?{q}&period=1y"), tok).await;
    assert_eq!(res.ok()["stat_cards"][0]["delta"], 1);
    assert_eq!(res.ok()["stat_cards"][0]["delta_type"], "increase");
    assert_eq!(res.ok()["stat_cards"][0]["period"], "30d");
    coded(&t.get(&format!("{C}/home-summary/"), Some(crew.tok(STRANGER))).await, 404, NOT_FOUND);

    drop_ig(&t.pool, &group).await;
    drop_org(&t.pool, &col).await;
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn campus_views_rank_colleges_and_trend_by_quarter() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "anc", 6).await;
    let u = &crew.users;
    let (cid, org) = company(&t.pool, &u[OWNER], "verified", &mark("anc")).await;
    let campus = mark("college");
    let col = college(&t.pool, &u[OWNER], &campus).await;
    member(&t.pool, &u[A], &col, None).await;
    member(&t.pool, &u[B], &col, None).await;
    let open = job(&t.pool, &cid, &u[OWNER], "Active", "Campus job").await;
    application(&t.pool, &open, &u[A], "Pending").await;
    application(&t.pool, &open, &u[B], "Pending").await;
    let done_task = task(&t.pool, &cid, &u[OWNER], "approved", None).await;
    log(&t.pool, &done_task, &u[A], 10, true).await;
    log(&t.pool, &done_task, &u[B], 5, false).await;
    let tok = Some(crew.tok(OWNER));

    let res = t.get(&format!("{C}/analytics/campus/"), tok).await;
    let row = |key: &str, n: i64| json!([{"campus_id": col, "campus_name": campus, key: n}]);
    assert_eq!(
        res.ok(),
        &json!({
            "job_applicants_by_campus": row("applicant_count", 2),
            "task_completers_by_campus": row("completer_count", 1),
            "event_attendees_by_campus": [],
        })
    );

    let trend = format!("{C}/analytics/campus/trend/");
    t.get(&trend, tok).await.assert_bad("campus_id query parameter is required.");
    for missing in ["nope", org.as_str()] {
        coded(&t.get(&format!("{trend}?campus_id={missing}"), tok).await, 404, "Campus organization not found.");
    }
    let res = t.get(&format!("{trend}?campus_id={col}&quarters=2"), tok).await;
    let today = chrono::Utc::now().date_naive();
    let (y, q) = (today.year(), today.month0() / 3 + 1);
    let body = res.ok();
    assert_eq!(body["campus_id"], col);
    assert_eq!(body["campus_name"], campus);
    let quarters = body["trend"].as_array().unwrap();
    assert_eq!(quarters.len(), 2, "{body}");
    assert_eq!(
        quarters[1],
        json!({"quarter": format!("Q{q} {y}"), "active_learners": 1, "job_applicants": 2, "karma_earned": 10,
               "sessions_held": 0})
    );
    assert_eq!(quarters[0]["active_learners"], 0);
    let res = t.get(&format!("{trend}?campus_id={col}&quarters=many"), tok).await;
    assert_eq!(res.ok()["trend"].as_array().unwrap().len(), 4);
    let res = t.get(&format!("{trend}?campus_id={col}&quarters=500"), tok).await;
    assert_eq!(res.ok()["trend"].as_array().unwrap().len(), 20);
    coded(&t.get(&format!("{trend}?campus_id={col}"), Some(crew.tok(STRANGER))).await, 404, NOT_FOUND);

    drop_org(&t.pool, &col).await;
    crew.drop(&t.pool).await;
}
