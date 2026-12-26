//! Task reports: the list with names and DRF datetimes, status changes
//! limited to three values and audited, and the pairs left at 405.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{Staff, assert_message};

const BASE: &str = "/api/v1/dashboard/task-report";

/// A report by `reporter` against `offender`, made by the Admin.
async fn report(s: &Staff, reporter: &str, offender: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO task_report (id, reporter_id, offender_id, message_id, reason, proof_link, status,
                                  created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, 'msg-1', 'spam', NULL, 'PENDING', ?, '2026-12-20 10:00:00', ?, '2026-12-20 11:30:00')",
    )
    .bind(&id)
    .bind(reporter)
    .bind(offender)
    .bind(&s.admin.id)
    .bind(&s.admin.id)
    .execute(s.pool())
    .await
    .unwrap();
    id
}

/// The listed report `id`, if any.
fn listed(res: &Value, id: &str) -> Option<Value> {
    res.as_array().unwrap().iter().find(|r| r["id"] == id).cloned()
}

#[tokio::test]
async fn reports_list_with_names_and_status_changes_are_audited() {
    let Some(mut s) = Staff::start().await else { return };
    let tag = s.admin.id[..8].to_owned();
    let reporter = s.user("trr", &format!("rs-adm-tr-r-{tag}"), None).await;
    let offender = s.user("tro", &format!("rs-adm-tr-o-{tag}"), None).await;
    let id = report(&s, &reporter.id, &offender.id).await;

    let all = s.get(&format!("{BASE}/")).await.ok().clone();
    assert_eq!(
        listed(&all, &id),
        Some(json!({"id": id, "reporter": format!("rs-adm-tr-r-{tag}"), "offender": format!("rs-adm-tr-o-{tag}"),
                    "message_id": "msg-1", "reason": "spam", "proof_link": null, "status": "PENDING",
                    "created_at": "2026-12-20T10:00:00Z", "updated_at": "2026-12-20T11:30:00Z"}))
    );
    assert!(listed(s.get(&format!("{BASE}/?status=PENDING")).await.ok(), &id).is_some());
    assert!(listed(s.get(&format!("{BASE}/?status=RESOLVED")).await.ok(), &id).is_none());

    let res = s.send("PUT", &format!("{BASE}/{id}/"), &json!({"status": "RESOLVED", "updated_by": "ignored"})).await;
    assert_eq!(res.general(), Some("Report status updated successfully"));
    res.ok();
    let row: (String, String) = sqlx::query_as("SELECT status, updated_by FROM task_report WHERE id = ?")
        .bind(&id)
        .fetch_one(s.pool())
        .await
        .unwrap();
    assert_eq!(row, ("RESOLVED".to_owned(), s.admin.id.clone()));
    assert!(listed(s.get(&format!("{BASE}/?status=RESOLVED")).await.ok(), &id).is_some());

    // An empty body keeps the status, and is still recorded.
    s.send("PUT", &format!("{BASE}/{id}/"), &json!({})).await.ok();
    let a = s.admin.id.clone();
    let o = Some(offender.id.clone());
    assert_eq!(
        s.audits("TASK_REPORT_STATUS", &id).await,
        [
            (a.clone(), o.clone(), json!({"status": "PENDING"}), json!({"status": "RESOLVED"})),
            (a, o, json!({"status": "RESOLVED"}), json!({"status": "RESOLVED"})),
        ]
    );
    s.finish().await;
}

#[tokio::test]
async fn a_status_is_one_of_three_and_an_unknown_report_is_refused() {
    let Some(mut s) = Staff::start().await else { return };
    let reporter = s.user("trr2", "Reporter", None).await;
    let offender = s.user("tro2", "Offender", None).await;
    let id = report(&s, &reporter.id, &offender.id).await;
    let path = format!("{BASE}/{id}/");

    let res = s.send("PUT", &path, &json!({"status": "done", "updated_by": ""})).await;
    assert_message(
        &res,
        &json!({"general": [], "status": ["\"done\" is not a valid choice."], "updated_by": ["This field may not be blank."]}),
    );
    let res = s.send("PUT", &path, &json!({"status": "x".repeat(21)})).await;
    assert_message(&res, &json!({"general": [], "status": ["Ensure this field has no more than 20 characters."]}));
    let res = s.send("PUT", &path, &json!({"status": "PENDING", "reason": "x"})).await;
    assert_message(&res, &json!({"general": [], "reason": ["Unknown field."]}));
    // The report is looked up before the body is read.
    s.send("PUT", &format!("{BASE}/no-such-report/"), &json!({"status": "nope"})).await.assert_bad("Report not found");
    let status: String =
        sqlx::query_scalar("SELECT status FROM task_report WHERE id = ?").bind(&id).fetch_one(s.pool()).await.unwrap();
    assert_eq!(status, "PENDING");
    assert_eq!(s.audits("TASK_REPORT_STATUS", &id).await, []);
    s.finish().await;
}

#[tokio::test]
async fn fellows_manage_reports_others_get_403_and_broken_pairs_405() {
    let Some(mut s) = Staff::start().await else { return };
    let fellow = s.user("trf", "Fellow", Some("Fellow")).await;
    let plain = s.user("trp", "Plain", None).await;
    let id = report(&s, &plain.id, &fellow.id).await;
    let (ft, pt) = (crate::common::token(&fellow), crate::common::token(&plain));
    s.t.get(&format!("{BASE}/"), Some(&ft)).await.ok();
    s.t.json("PUT", &format!("{BASE}/{id}/"), Some(&ft), &json!({"status": "REJECTED"})).await.ok();
    assert_eq!(s.t.get(&format!("{BASE}/"), Some(&pt)).await.status, StatusCode::FORBIDDEN);
    let res = s.t.json("PUT", &format!("{BASE}/{id}/"), Some(&pt), &json!({"status": "PENDING"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    // W5-TRP-1, W5-TRP-3.
    for (method, path) in
        [("PUT", format!("{BASE}/")), ("GET", format!("{BASE}/{id}/")), ("GET", format!("{BASE}/group-by-reporter/"))]
    {
        assert_eq!(s.send(method, &path, &json!({})).await.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
    }
    s.finish().await;
}
