//! `jobs/`, `jobs/pending/` and `jobs/{id}/`: who may post, read, edit and
//! delete (owner ruling Q1, W4-COM-24), the strict fields with enum values
//! matched ignoring case (W4-COM-6) and integer rule values (W4-COM-7), the
//! mentor's cap under the company's row lock (W4-COM-13), and lists newest
//! first (W4-COM-22).

use companies::actor::{MANAGERS_ONLY, MENTOR_INACTIVE};
use companies::jobs::NOT_FOUND;
use companies::jobs::read::NOT_PENDING_VIEWER;
use companies::jobs::write::{FOR_APPROVAL, NO_COMPANY, REJECTED_LOCKED};
use platform::form::REQUIRED;
use serde_json::{Value, json};

use super::{C, Crew, coded, column, company, done, fields, job, link, mark, mentor, note, notes};
use crate::common::{TestApp, adding_accounts, json_request};

/// Owner 0, co-admin 1, mentor 2, inactive mentor 3, stranger 4, mentor 5.
async fn staff(t: &TestApp, tag: &str) -> (Crew, String, String) {
    let crew = Crew::new(&t.pool, tag, 6).await;
    let m = mark(tag);
    let (id, org) = company(&t.pool, &crew.users[0], "verified", &m).await;
    link(&t.pool, &id, &crew.users[1], &crew.users[0], "Accepted").await;
    mentor(&t.pool, &crew.users[2], &org, true).await;
    mentor(&t.pool, &crew.users[3], &org, false).await;
    mentor(&t.pool, &crew.users[5], &org, true).await;
    (crew, id, m)
}

fn ids(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|j| j["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn posting_jobs() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let (crew, id, m) = staff(&t, "jobc").await;
    let path = format!("{C}/jobs/");
    let post = |i: usize, body: Value| {
        let (t, tok, path) = (&t, crew.tok(i).to_owned(), &path);
        async move { t.json("POST", path, Some(&tok), &body).await }
    };
    let title = format!("{m} dev");
    coded(&post(4, json!({"title": title, "job_type": "Remote"})).await, 403, NO_COMPANY);
    coded(&post(3, json!({"title": title, "job_type": "Remote"})).await, 403, MENTOR_INACTIVE);
    fields(&post(0, json!({})).await, json!({"title": [REQUIRED], "job_type": [REQUIRED]}));
    fields(
        &post(0, json!({"title": title, "job_type": "Remote", "status": "Active"})).await,
        json!({"status": ["Unknown field."]}),
    );
    fields(
        &post(0, json!({"title": title, "job_type": "Freelance"})).await,
        json!({"job_type": ["\"Freelance\" is not a valid choice."]}),
    );
    let res = post(0, json!({"title": title, "job_type": "remote", "duration_value": 3})).await;
    fields(&res, json!({"duration_unit": ["duration_unit is required when duration_value is provided."]}));
    let res = post(0, json!({"title": title, "job_type": "remote", "hourly_rate": "12.345"})).await;
    fields(&res, json!({"hourly_rate": ["Ensure that there are no more than 2 decimal places."]}));
    let res = post(
        0,
        json!({"title": title, "job_type": "Gig", "rules": [{"rule_type": "min_karma", "rule_value": "lots"}]}),
    )
    .await;
    fields(&res, json!({"rules": [{"rule_value": ["rule_value must be an integer when rule_type is 'min_karma'."]}]}));
    let body = json!({"title": title, "job_type": "full-time", "duration_value": 3, "duration_unit": "Weeks",
                      "certificate_provided": "", "hourly_rate": "12.5", "deliverables": ["code"],
                      "rules": [{"rule_type": "min_karma", "rule_value": "10"}]});
    let res = post(0, body.clone()).await;
    assert_eq!(res.general(), Some("Job posted successfully."));
    let made = res.ok().clone();
    let jid = made["id"].as_str().unwrap().to_owned();
    let rule = made["rules"][0]["id"].clone();
    assert_eq!(
        made,
        json!({"id": jid, "title": title, "experience": null, "job_description": null, "location": null,
               "salary_range": null, "job_type": "Full-Time", "duration_value": 3, "duration_unit": "weeks",
               "hourly_rate": "12.50", "deliverables": ["code"], "stipend": null, "certificate_provided": null,
               "expires_at": null, "rules": [{"id": rule, "rule_type": "min_karma", "rule_value": "10"}]})
    );
    assert_eq!(column(&t.pool, "company_jobs", "status", &jid).await.as_deref(), Some("Draft"));
    let res = post(1, json!({"title": format!("{m} co"), "job_type": "Gig"})).await;
    assert_eq!(res.general(), Some("Job posted successfully."));
    assert_eq!(
        column(&t.pool, "company_jobs", "status", res.ok()["id"].as_str().unwrap()).await.as_deref(),
        Some("Draft")
    );
    let res = post(2, json!({"title": format!("{m} mentor"), "job_type": "Gig"})).await;
    assert_eq!(res.general(), Some("Job submitted for approval successfully."));
    let mine = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(column(&t.pool, "company_jobs", "status", &mine).await.as_deref(), Some("Pending Approval"));
    let waiting = note("Job Posting Awaiting Approval", &format!("A job \"{m} mentor\" is awaiting your approval."));
    assert_eq!(notes(&t.pool, crew.id(0), &mine).await, [waiting]);
    for i in 0..3 {
        job(&t.pool, &id, &crew.users[2], if i == 0 { "Needs Revision" } else { "Pending Approval" }, &m).await;
    }
    // A new posting would wait on the held company row (its foreign key), so the fifth is a draft submitted meanwhile.
    let fifth = job(&t.pool, &id, &crew.users[2], "Draft", &m).await;
    let lock = "SELECT id FROM company WHERE id = ? FOR UPDATE";
    let req =
        json_request("POST", &path, Some(crew.tok(2)), &json!({"title": format!("{m} fifth"), "job_type": "Gig"}));
    let res = t
        .behind_rows(lock, &id, req, async {
            sqlx::query("UPDATE company_jobs SET status = 'Pending Approval' WHERE id = ?")
                .bind(&fifth)
                .execute(&t.pool)
                .await
                .unwrap();
        })
        .await;
    let cap = "You already have 5 pending/needs-revision job postings. Resolve those before submitting more.";
    coded(&res, 429, cap);
    assert_eq!(
        post(5, json!({"title": format!("{m} other"), "job_type": "Gig"})).await.general(),
        Some("Job submitted for approval successfully.")
    );
    crate::projects::assert_405(&t, Some(crew.tok(0)), &[("PUT", path.clone()), ("DELETE", path.clone())]).await;
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn reading_jobs() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let (crew, id, m) = staff(&t, "jobr").await;
    let (owner, guide) = (&crew.users[0], &crew.users[2]);
    let active = job(&t.pool, &id, owner, "Active", &format!("{m} active")).await;
    let draft = job(&t.pool, &id, owner, "Draft", &format!("{m} draft")).await;
    let waiting = job(&t.pool, &id, guide, "Pending Approval", &format!("{m} waiting")).await;
    let own = job(&t.pool, &id, guide, "Needs Revision", &format!("{m} own")).await;
    let gone = job(&t.pool, &id, owner, "Active", &format!("{m} gone")).await;
    sqlx::query("UPDATE company_jobs SET is_deleted = 1 WHERE id = ?").bind(&gone).execute(&t.pool).await.unwrap();
    for (minutes, j) in [(4, &active), (3, &draft), (2, &waiting), (1, &own)] {
        sqlx::query("UPDATE company_jobs SET created_at = UTC_TIMESTAMP() - INTERVAL ? MINUTE WHERE id = ?")
            .bind(minutes)
            .bind(j)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    let order = [own.clone(), waiting.clone(), draft.clone(), active.clone()];
    let get = |i: usize, path: String| {
        let (t, tok) = (&t, crew.tok(i).to_owned());
        async move { t.get(&path, Some(&tok)).await }
    };
    let list = format!("{C}/jobs/");
    for i in [0, 1] {
        assert_eq!(ids(get(i, list.clone()).await.ok()), order);
    }
    let mentor_sees: Vec<String> = order.iter().filter(|j| [&active, &waiting, &own].contains(j)).cloned().collect();
    assert_eq!(ids(get(2, list.clone()).await.ok()), mentor_sees, "active postings and their own");
    assert_eq!(ids(get(5, list.clone()).await.ok()), [active.as_str()]);
    coded(&get(3, list.clone()).await, 403, MENTOR_INACTIVE);
    coded(&get(4, list.clone()).await, 404, companies::profile::NOT_FOUND);
    assert_eq!(ids(get(0, format!("{list}?search=draft")).await.ok()), [draft.as_str()]);
    let pending = format!("{C}/jobs/pending/");
    assert_eq!(ids(get(1, pending.clone()).await.ok()), [waiting.as_str()]);
    coded(&get(2, pending.clone()).await, 403, NOT_PENDING_VIEWER);
    coded(&get(3, pending).await, 403, MENTOR_INACTIVE);
    let one = |j: &str| format!("{C}/jobs/{j}/");
    let res = get(0, one(&own)).await;
    assert_eq!(res.ok()["rejection_reason"], json!("Fix the pay"), "the company sees the note");
    assert_eq!(res.ok()["status"], json!("Needs Revision"));
    assert_eq!(get(2, one(&own)).await.ok()["id"], json!(own));
    assert_eq!(get(2, one(&active)).await.ok()["id"], json!(active));
    for (i, j) in [(2, &draft), (5, &own), (4, &active), (0, &gone)] {
        coded(&get(i, one(j)).await, 404, NOT_FOUND);
    }
    coded(&get(3, one(&active)).await, 403, MENTOR_INACTIVE);
    sqlx::query("UPDATE company SET status = 'deactivated' WHERE id = ?").bind(&id).execute(&t.pool).await.unwrap();
    coded(&get(0, one(&active)).await, 404, NOT_FOUND);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn editing_and_deleting_jobs() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let (crew, id, m) = staff(&t, "jobe").await;
    let (owner, guide) = (&crew.users[0], &crew.users[2]);
    let draft = job(&t.pool, &id, guide, "Draft", &format!("{m} draft")).await;
    let returned = job(&t.pool, &id, guide, "Needs Revision", &format!("{m} returned")).await;
    let rejected = job(&t.pool, &id, guide, "Rejected", &format!("{m} rejected")).await;
    let active = job(&t.pool, &id, owner, "Active", &format!("{m} active")).await;
    let theirs = job(&t.pool, &id, &crew.users[5], "Draft", &format!("{m} theirs")).await;
    sqlx::query(
        "INSERT INTO company_job_rules (id, job_id, rule_type, rule_value, created_at, updated_at)
         VALUES (UUID(), ?, 'min_karma', '10', UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&active)
    .execute(&t.pool)
    .await
    .unwrap();
    let patch = |i: usize, j: &str, body: Value| {
        let (t, tok, path) = (&t, crew.tok(i).to_owned(), format!("{C}/jobs/{j}/"));
        async move { t.json("PATCH", &path, Some(&tok), &body).await }
    };
    let status = |j: String| {
        let t = &t;
        async move { column(&t.pool, "company_jobs", "status", &j).await.unwrap() }
    };
    let res = patch(2, &draft, json!({"title": format!("{m} draft 2"), "location": "Kochi"})).await;
    assert_eq!(res.general(), Some("Job updated successfully."));
    let keys: Vec<&str> = res.ok().as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, companies::jobs::form::UPDATE);
    assert_eq!((&res.ok()["status"], &res.ok()["location"]), (&json!("Draft"), &json!("Kochi")));
    let res = patch(2, &draft, json!({"status": "Active"})).await;
    assert_eq!((res.general(), &res.ok()["status"]), (Some(FOR_APPROVAL), &json!("Pending Approval")));
    let waiting = note("Job Posting Awaiting Approval", &format!("A job \"{m} draft 2\" is awaiting your approval."));
    assert_eq!(notes(&t.pool, &owner.id, &draft).await, [waiting]);
    assert_eq!(patch(2, &returned, json!({"status": "Active"})).await.general(), Some(FOR_APPROVAL));
    assert_eq!(status(returned.clone()).await, "Pending Approval");
    coded(&patch(2, &draft, json!({"status": "Closed"})).await, 403, MANAGERS_ONLY);
    coded(&patch(2, &active, json!({"title": "x"})).await, 403, MANAGERS_ONLY);
    coded(&patch(2, &theirs, json!({"title": "x"})).await, 404, NOT_FOUND);
    coded(&patch(3, &draft, json!({"title": "x"})).await, 403, MENTOR_INACTIVE);
    coded(&patch(4, &draft, json!({"title": "x"})).await, 404, NOT_FOUND);
    coded(&patch(0, &rejected, json!({"title": "x"})).await, 403, REJECTED_LOCKED);
    fields(&patch(0, &active, json!({"status": "Open"})).await, json!({"status": ["\"Open\" is not a valid choice."]}));
    fields(&patch(0, &active, json!({"id": "x"})).await, json!({"id": ["Unknown field."]}));
    let res = patch(0, &active, json!({"rules": [{"rule_type": "min_level", "rule_value": "2"}]})).await;
    assert_eq!(
        res.ok()["rules"].as_array().map(|r| (r.len(), r[0]["rule_type"].clone())),
        Some((1, json!("min_level")))
    );
    let res = patch(1, &active, json!({"status": "Closed"})).await;
    assert_eq!((res.general(), &res.ok()["status"]), (Some("Job updated successfully."), &json!("Closed")));
    assert_eq!(status(active.clone()).await, "Closed");
    let delete = |i: usize, j: &str| {
        let (t, tok, path) = (&t, crew.tok(i).to_owned(), format!("{C}/jobs/{j}/"));
        async move { t.json("DELETE", &path, Some(&tok), &json!({})).await }
    };
    coded(&delete(2, &draft).await, 403, MANAGERS_ONLY);
    done(&delete(1, &draft).await, "Job deleted successfully.");
    assert_eq!(column(&t.pool, "company_jobs", "is_deleted", &draft).await.as_deref(), Some("1"));
    coded(&delete(0, &draft).await, 404, NOT_FOUND);
    crate::projects::assert_405(
        &t,
        Some(crew.tok(0)),
        &[
            ("PUT", format!("{C}/jobs/{active}/")),
            ("POST", format!("{C}/jobs/{active}/")),
            ("POST", format!("{C}/jobs/pending/")),
        ],
    )
    .await;
    crew.drop(&t.pool).await;
}
