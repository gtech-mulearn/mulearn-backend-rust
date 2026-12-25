//! The two sides of an application. The company: applicants on both mounts
//! (owner ruling Q10), a mentor's own jobs only, decisions by the owner or
//! a co-admin (Q1) with the status matched ignoring case (W4-COM-6) and a
//! selected one kept. The applicant: their list with each job as the board
//! shows it (W4-COM-4), withdrawal and resubmission to a listed job
//! (W4-COM-8).

use companies::actor::MANAGERS_ONLY;
use companies::applications::NO_OPEN_JOB;
use companies::applications::manage::NO_APPLICATION;
use serde_json::{Value, json};

use super::{C, Crew, application, coded, column, company, done, fields, job, link, mark, mentor, note, notes};
use crate::common::{TestApp, adding_accounts};

fn ids(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn the_company_decides() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "dec", 6).await;
    let m = mark("dec");
    let owner = &crew.users[0];
    let (id, org) = company(&t.pool, owner, "verified", &m).await;
    link(&t.pool, &id, &crew.users[1], owner, "Accepted").await;
    mentor(&t.pool, &crew.users[2], &org, true).await;
    let open = job(&t.pool, &id, owner, "Active", &format!("{m} open")).await;
    let theirs = job(&t.pool, &id, &crew.users[2], "Active", &format!("{m} theirs")).await;
    let first = application(&t.pool, &open, &crew.users[3], "Pending").await;
    let second = application(&t.pool, &open, &crew.users[4], "Pending").await;
    sqlx::query("UPDATE user_job_application SET applied_at = applied_at + INTERVAL 1 MINUTE WHERE id = ?")
        .bind(&second)
        .execute(&t.pool)
        .await
        .unwrap();
    let other = application(&t.pool, &theirs, &crew.users[5], "Pending").await;
    let get = |i: usize, path: String| {
        let (t, tok) = (&t, crew.tok(i).to_owned());
        async move { t.get(&path, Some(&tok)).await }
    };
    let list = format!("{C}/jobs/{open}/applications/");
    let body = get(0, list.clone()).await.ok().clone();
    assert_eq!(ids(&body), [second.clone(), first.clone()], "newest first");
    assert_eq!(get(1, format!("{C}/jobs/{open}/apply/")).await.ok(), &body, "the second mount");
    let email: String =
        sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(crew.id(3)).fetch_one(&t.pool).await.unwrap();
    let mut row = body["data"][1].clone();
    assert!(row["applied_at"].is_string());
    row.as_object_mut().unwrap().remove("applied_at");
    assert_eq!(
        row,
        json!({"id": first, "job": open, "applicant_name": "Throwaway", "applicant_email": email,
               "resume_link": "https://cv.example.com/a", "cover_letter": null, "status": "Pending",
               "rejection_reason": null})
    );
    assert_eq!(ids(get(0, format!("{list}?sortBy=applied_at")).await.ok()), [first.clone(), second.clone()]);
    coded(&get(2, list.clone()).await, 403, MANAGERS_ONLY);
    assert_eq!(ids(get(2, format!("{C}/jobs/{theirs}/applications/")).await.ok()), [other.as_str()]);
    coded(&get(5, list.clone()).await, 404, companies::jobs::NOT_FOUND);
    let decide = |i: usize, app: &str, body: Value| {
        let (t, tok, path) = (&t, crew.tok(i).to_owned(), format!("{C}/applications/{app}/status/"));
        async move { t.json("PATCH", &path, Some(&tok), &body).await }
    };
    coded(&decide(2, &other, json!({"status": "Shortlisted"})).await, 403, MANAGERS_ONLY);
    coded(&decide(5, &first, json!({"status": "Shortlisted"})).await, 404, NO_APPLICATION);
    let reason = "A rejection reason is required when rejecting an application.";
    fields(&decide(0, &first, json!({"status": "rejected"})).await, json!({"rejection_reason": [reason]}));
    fields(
        &decide(0, &first, json!({"status": "Hired"})).await,
        json!({"status": ["\"Hired\" is not a valid choice."]}),
    );
    fields(&decide(0, &first, json!({"job": "x", "notes": "y"})).await, json!({"notes": ["Unknown field."]}));
    let res = decide(1, &first, json!({"status": "rejected", "rejection_reason": "Too junior"})).await;
    assert_eq!(res.general(), Some("Application status updated successfully."));
    assert_eq!((&res.ok()["status"], &res.ok()["rejection_reason"]), (&json!("Rejected"), &json!("Too junior")));
    let told = |s: &str| note("Application Status Updated", &format!("Your application for \"{m} open\" is now {s}."));
    assert_eq!(notes(&t.pool, crew.id(3), &first).await, [told("Rejected")]);
    let res = decide(0, &first, json!({"status": "In-Review"})).await;
    let kept = (&res.ok()["status"], &res.ok()["rejection_reason"]);
    assert_eq!(kept, (&json!("In-Review"), &json!("Too junior")), "a status alone keeps the reason");
    let res = decide(0, &second, json!({"status": "SELECTED"})).await;
    assert_eq!(res.ok()["status"], json!("Selected"));
    let locked = "Cannot change the status of a selected application.";
    fields(&decide(0, &second, json!({"status": "Pending"})).await, json!({"status": [locked]}));
    let res = decide(0, &second, json!({"rejection_reason": "Kept on file"})).await;
    assert_eq!((&res.ok()["status"], &res.ok()["rejection_reason"]), (&json!("Selected"), &json!("Kept on file")));
    sqlx::query("UPDATE company_jobs SET is_deleted = 1 WHERE id = ?").bind(&open).execute(&t.pool).await.unwrap();
    coded(&get(0, list.clone()).await, 404, companies::jobs::NOT_FOUND);
    crate::projects::assert_405(
        &t,
        Some(crew.tok(0)),
        &[("GET", format!("{C}/applications/{first}/status/")), ("PUT", list)],
    )
    .await;
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn the_applicant_side() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "mine", 3).await;
    let mk = mark("mine");
    let owner = &crew.users[0];
    let (id, _) = company(&t.pool, owner, "verified", &mk).await;
    let a = job(&t.pool, &id, owner, "Active", &format!("{mk} a")).await;
    let b = job(&t.pool, &id, owner, "Active", &format!("{mk} b")).await;
    let z = job(&t.pool, &id, owner, "Active", &format!("{mk} z")).await;
    sqlx::query("UPDATE company_jobs SET rejection_reason = 'Internal note' WHERE id = ?")
        .bind(&a)
        .execute(&t.pool)
        .await
        .unwrap();
    let me = &crew.users[1];
    let refused = application(&t.pool, &a, me, "Rejected").await;
    let chosen = application(&t.pool, &b, me, "Selected").await;
    application(&t.pool, &z, me, "Pending").await;
    sqlx::query("UPDATE company_jobs SET is_deleted = 1 WHERE id = ?").bind(&z).execute(&t.pool).await.unwrap();
    sqlx::query("UPDATE user_job_application SET applied_at = applied_at + INTERVAL 1 MINUTE WHERE id = ?")
        .bind(&chosen)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = t.get(&format!("{C}/applications/me/"), Some(crew.tok(1))).await;
    let body = res.ok();
    assert_eq!(ids(body), [chosen.clone(), refused.clone()], "a deleted job's application is not shown");
    let first = &body["data"][1];
    let keys: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["id", "job", "resume_link", "cover_letter", "status", "rejection_reason", "applied_at"]);
    assert_eq!((&first["job"]["id"], &first["job"]["rejection_reason"]), (&json!(a), &Value::Null), "W4-COM-4");
    assert_eq!(first["status"], json!("Rejected"));
    let res = t.get(&format!("{C}/applications/me/?search=Selected"), Some(crew.tok(1))).await;
    assert_eq!(ids(res.ok()), [chosen.as_str()]);
    let path = |app: &str, what: &str| format!("{C}/applications/{app}/{what}/");
    let send = |i: usize, method: &'static str, p: String, body: Value| {
        let (t, tok) = (&t, crew.tok(i).to_owned());
        async move { t.json(method, &p, Some(&tok), &body).await }
    };
    let not_theirs = "Application not found or you do not have permission to withdraw it.";
    coded(&send(2, "DELETE", path(&refused, "withdraw"), json!({})).await, 404, not_theirs);
    coded(
        &send(1, "DELETE", path(&chosen, "withdraw"), json!({})).await,
        403,
        "A selected application cannot be withdrawn.",
    );
    let only = "Only rejected or withdrawn applications can be resubmitted.";
    send(1, "PATCH", path(&chosen, "resubmit"), json!({})).await.assert_bad(only);
    coded(
        &send(2, "PATCH", path(&refused, "resubmit"), json!({})).await,
        404,
        "Application not found or access denied.",
    );
    let res = send(1, "PATCH", path(&refused, "resubmit"), json!({"resume_link": "ftp://x"})).await;
    fields(&res, json!({"resume_link": ["Enter a valid URL."]}));
    let res = send(1, "PATCH", path(&refused, "resubmit"), json!({"status": "Selected"})).await;
    fields(&res, json!({"status": ["Unknown field."]}));
    let new_cv = json!({"resume_link": "https://cv.example.com/new"});
    done(&send(1, "PATCH", path(&refused, "resubmit"), new_cv).await, "Application resubmitted successfully.");
    let read = |c: &'static str| {
        let (t, refused) = (&t, refused.clone());
        async move { column(&t.pool, "user_job_application", c, &refused).await }
    };
    assert_eq!(read("status").await.as_deref(), Some("Pending"));
    assert_eq!(read("rejection_reason").await, None);
    assert_eq!(read("resume_link").await.as_deref(), Some("https://cv.example.com/new"));
    done(&send(1, "DELETE", path(&refused, "withdraw"), json!({})).await, "Application withdrawn successfully.");
    assert_eq!(read("status").await.as_deref(), Some("Withdrawn"));
    done(&send(1, "PATCH", path(&refused, "resubmit"), json!({})).await, "Application resubmitted successfully.");
    assert_eq!(read("resume_link").await.as_deref(), Some("https://cv.example.com/new"), "kept when not sent");
    send(1, "DELETE", path(&refused, "withdraw"), json!({})).await.ok();
    sqlx::query("UPDATE company_jobs SET status = 'Closed' WHERE id = ?").bind(&a).execute(&t.pool).await.unwrap();
    coded(&send(1, "PATCH", path(&refused, "resubmit"), json!({})).await, 404, NO_OPEN_JOB);
    assert_eq!(read("status").await.as_deref(), Some("Withdrawn"));
    crate::projects::assert_405(
        &t,
        Some(crew.tok(1)),
        &[
            ("POST", format!("{C}/applications/me/")),
            ("GET", path(&refused, "withdraw")),
            ("POST", path(&refused, "resubmit")),
        ],
    )
    .await;
    crew.drop(&t.pool).await;
}
