//! The owner's review of waiting postings: approve (never one's own; the
//! note cleared, owner ruling Q6), request changes and reject, each by the
//! owner or a co-admin (Q1) with the author told; notes over 500
//! characters refused (W4-COM-19).

use companies::jobs::review::NOT_PENDING;
use companies::jobs::write::FOR_APPROVAL;
use serde_json::json;

use super::{C, Crew, coded, column, company, done, job, link, mark, mentor, note, notes};
use crate::common::{TestApp, adding_accounts, assert_whole_keys, fraction};

#[tokio::test]
async fn reviewing_waiting_postings() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "rev", 4).await;
    let m = mark("rev");
    let (owner, guide) = (&crew.users[0], &crew.users[2]);
    let (id, org) = company(&t.pool, owner, "verified", &m).await;
    link(&t.pool, &id, &crew.users[1], owner, "Accepted").await;
    mentor(&t.pool, guide, &org, true).await;
    let theirs = job(&t.pool, &id, guide, "Pending Approval", &format!("{m} theirs")).await;
    let owners = job(&t.pool, &id, owner, "Pending Approval", &format!("{m} owners")).await;
    let draft = job(&t.pool, &id, guide, "Draft", &format!("{m} draft")).await;
    let spam = job(&t.pool, &id, guide, "Pending Approval", &format!("{m} spam")).await;
    let act = |i: usize, j: &str, what: &str, body: serde_json::Value| {
        let (t, tok, path) = (&t, crew.tok(i).to_owned(), format!("{C}/jobs/{j}/{what}/"));
        async move { t.json("POST", &path, Some(&tok), &body).await }
    };
    let status = |j: String| {
        let t = &t;
        async move { column(&t.pool, "company_jobs", "status", &j).await.unwrap() }
    };
    for i in [2, 3] {
        coded(&act(i, &theirs, "approve", json!({})).await, 403, "You are not authorized to approve this job.");
    }
    coded(&act(0, &owners, "approve", json!({})).await, 403, "You cannot approve your own job posting.");
    done(&act(1, &owners, "approve", json!({})).await, "Job approved and published successfully.");
    assert_eq!(fraction(&t.pool, "company_jobs", "approved_at", &owners).await, Some(0), "whole seconds");
    assert_whole_keys(&t.pool, &owners).await;
    act(0, &draft, "approve", json!({})).await.assert_bad(NOT_PENDING);
    coded(&act(0, "no-such-job", "approve", json!({})).await, 404, "Job not found.");

    act(0, &theirs, "request-changes", json!({"note": "  "})).await.assert_bad("A revision note is required.");
    let long = "x".repeat(501);
    act(0, &theirs, "request-changes", json!({"note": long}))
        .await
        .assert_bad("Ensure this field has no more than 500 characters.");
    coded(
        &act(2, &theirs, "request-changes", json!({"note": "Mine"})).await,
        403,
        "Only the company owner can request changes.",
    );
    coded(
        &act(0, &draft, "request-changes", json!({"note": "x"})).await,
        404,
        "Job not found or not pending approval.",
    );
    done(
        &act(1, &theirs, "request-changes", json!({"note": " Add the pay. "})).await,
        "Revision requested. Mentor notified.",
    );
    assert_eq!(status(theirs.clone()).await, "Needs Revision");
    assert_eq!(column(&t.pool, "company_jobs", "rejection_reason", &theirs).await.as_deref(), Some("Add the pay."));
    let res = t
        .json("PATCH", &format!("{C}/jobs/{theirs}/"), Some(crew.tok(2)), &json!({"status": "Pending Approval"}))
        .await;
    assert_eq!(res.general(), Some(FOR_APPROVAL));
    done(&act(0, &theirs, "approve", json!({})).await, "Job approved and published successfully.");
    assert_eq!(status(theirs.clone()).await, "Active");
    assert_eq!(column(&t.pool, "company_jobs", "rejection_reason", &theirs).await, None, "owner ruling Q6");
    assert_eq!(column(&t.pool, "company_jobs", "approved_by", &theirs).await, Some(owner.id.clone()));
    assert_eq!(
        notes(&t.pool, &guide.id, &theirs).await,
        [
            note(
                "Job Posting Approved",
                &format!("Your job posting \"{m} theirs\" has been approved and is now live.")
            ),
            note("Job Posting Needs Revision", &format!("Your job \"{m} theirs\" needs changes: Add the pay.")),
        ]
    );
    let res = t.get(&format!("{C}/profile/public/{m}/jobs/"), None).await;
    assert_eq!(res.ok()["pagination"]["count"], 2, "both approved postings are live");

    act(0, &spam, "reject", json!({})).await.assert_bad("A rejection reason is required.");
    coded(&act(2, &spam, "reject", json!({"reason": "No"})).await, 403, "You are not authorized to reject this job.");
    done(&act(0, &spam, "reject", json!({"reason": "Spam"})).await, "Job rejected successfully.");
    assert_eq!(status(spam.clone()).await, "Rejected");
    assert_eq!(column(&t.pool, "company_jobs", "rejection_reason", &spam).await.as_deref(), Some("Spam"));
    let rejected = note("Job Posting Rejected", &format!("Your job posting \"{m} spam\" was rejected. Reason: Spam"));
    assert_eq!(notes(&t.pool, &guide.id, &spam).await, [rejected]);
    act(0, &spam, "reject", json!({"reason": "Again"})).await.assert_bad(NOT_PENDING);
    coded(&act(0, "no-such-job", "reject", json!({"reason": "x"})).await, 404, "Job not found.");
    crate::projects::assert_405(
        &t,
        Some(crew.tok(0)),
        &[
            ("GET", format!("{C}/jobs/{spam}/approve/")),
            ("PATCH", format!("{C}/jobs/{spam}/reject/")),
            ("GET", format!("{C}/jobs/{spam}/request-changes/")),
        ],
    )
    .await;
    crew.drop(&t.pool).await;
}
