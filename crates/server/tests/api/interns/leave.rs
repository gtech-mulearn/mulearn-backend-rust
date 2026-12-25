//! Leave: the request (server-side `duration_days`, F-Q6, W4-INT-6), its
//! date rules and the overlap check under the user lock (W4-INT-22),
//! reads, cancel and the balance with WFH apart.

use axum::http::StatusCode;
use chrono::Duration;
use serde_json::{Value, json};

use super::{Cast, I, start};
use crate::common::at_once;

fn utc_today() -> chrono::NaiveDate {
    chrono::Utc::now().date_naive()
}

fn body(kind: &str, from: i64, to: i64) -> Value {
    let d = |n| (utc_today() + Duration::days(n)).to_string();
    json!({"leave_type": kind, "start_date": d(from), "end_date": d(to), "reason": "Fever", "duration_days": 99})
}

#[tokio::test]
async fn a_request_is_checked_then_stored_with_its_own_length() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "lva", 1).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    let path = format!("{I}/leave/");
    let post = |b: Value| {
        let (t, path, tok) = (&t, path.clone(), cast.tokens[0].clone());
        async move { t.json("POST", &path, Some(&tok), &b).await }
    };
    let field = |res: &crate::common::Res, key: &str| {
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
        res.response()[key][0].as_str().unwrap_or_default().to_owned()
    };

    let res = post(json!({"leave_type": "VACATION", "x": 1})).await;
    assert_eq!(res.response(), &json!({"x": ["Unknown field."]}));
    assert_eq!(
        field(&post(json!({"leave_type": "VACATION"})).await, "leave_type"),
        "\"VACATION\" is not a valid choice."
    );
    assert_eq!(field(&post(body("SICK", 3, 2)).await, "start_date"), "Start date must be before or equal to end date.");
    assert_eq!(
        field(&post(body("SICK", 1, 31)).await, "end_date"),
        "A single leave request cannot exceed 30 consecutive days."
    );
    assert_eq!(
        field(&post(body("SICK", 55, 62)).await, "end_date"),
        format!(
            "Leave can't go past the end of your internship ({}).",
            (super::today() + Duration::days(60)).format("%d %b %Y")
        )
    );
    assert_eq!(field(&post(body("SICK", -12, -11)).await, "start_date"), "You weren't in the program on that date.");

    let res = post(body("WFH", 1, 3)).await;
    assert_eq!(res.general(), Some("Leave request submitted successfully."), "{}", res.json);
    let (days, team_id, status): (i64, String, String) =
        sqlx::query_as("SELECT duration_days, team_id, status FROM intern_leave_request WHERE user_id = ?")
            .bind(cast.id(0))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!((days, team_id.as_str(), status.as_str()), (3, team.as_str(), "PENDING"));
    let new: String = sqlx::query_scalar(
        "SELECT CAST(new_data AS CHAR) FROM system_action_log WHERE subject_user_id = ? AND action_type = 'INTERN_LEAVE_REQUEST'",
    )
    .bind(cast.id(0))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let new: Value = serde_json::from_str(&new).unwrap();
    assert_eq!(new["duration_days"], json!(3));
    assert_eq!(
        field(&post(body("SICK", 2, 4)).await, "date_range"),
        "You already have a pending or approved leave request during this period."
    );
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn parallel_requests_for_one_period_store_one() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "lvb", 1).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    let requests = (0..4).map(|_| (cast.tokens[0].clone(), body("CASUAL", 5, 6))).collect();
    let statuses = at_once(&t, "POST", &format!("{I}/leave/"), requests).await;
    assert_eq!(statuses.iter().filter(|s| **s == StatusCode::OK).count(), 1, "{statuses:?}");
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM intern_leave_request WHERE user_id = ?")
        .bind(cast.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(stored, 1);
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn reads_cancel_and_balance() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "lvc", 2).await;
    let team = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &team, false).await;
    cast.join(&t.pool, &core, 1, &team, false).await;
    for (kind, from, to) in [("SICK", 1, 2), ("WFH", 4, 6), ("CASUAL", 8, 8)] {
        t.json("POST", &format!("{I}/leave/"), Some(cast.tok(0)), &body(kind, from, to)).await.ok();
    }
    sqlx::query("UPDATE intern_leave_request SET status = 'APPROVED' WHERE user_id = ? AND leave_type <> 'CASUAL'")
        .bind(cast.id(0))
        .execute(&t.pool)
        .await
        .unwrap();
    let balance = t.get(&format!("{I}/leave/balance/"), Some(cast.tok(0))).await;
    assert_eq!(
        balance.ok(),
        &json!({"SICK": {"used": 2}, "CASUAL": {"used": 0}, "WFH": {"used": 3}, "EMERGENCY": {"used": 0}})
    );

    let list = t.get(&format!("{I}/leave/?search=casual"), Some(cast.tok(0))).await;
    let rows = list.ok()["data"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 1);
    let id = rows[0]["id"].as_str().unwrap().to_owned();
    let keys: Vec<&str> = rows[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "leave_type",
            "start_date",
            "end_date",
            "reason",
            "team",
            "status",
            "review_note",
            "reviewed_by",
            "reviewed_at",
            "created_at"
        ]
    );
    assert_eq!(t.get(&format!("{I}/leave/history/"), Some(cast.tok(0))).await.ok()["pagination"]["count"], json!(3));
    assert_eq!(t.get(&format!("{I}/leave/{id}/cancel/"), Some(cast.tok(0))).await.ok()["id"], json!(id));
    t.get(&format!("{I}/leave/{id}/"), Some(cast.tok(1))).await.assert_bad("Leave request not found.");

    let cancel = format!("{I}/leave/{id}/cancel/");
    t.json("PATCH", &cancel, Some(cast.tok(1)), &json!({"action": "cancel"}))
        .await
        .assert_bad("Pending leave request not found.");
    t.json("PATCH", &cancel, Some(cast.tok(0)), &json!({"action": "withdraw"})).await.assert_bad("Invalid action.");
    let res = t.json("PATCH", &format!("{I}/leave/{id}/"), Some(cast.tok(0)), &json!({"action": "cancel"})).await;
    assert_eq!(res.general(), Some("Leave request cancelled."), "{}", res.json);
    t.json("PATCH", &cancel, Some(cast.tok(0)), &json!({"action": "cancel"}))
        .await
        .assert_bad("Pending leave request not found.");
    cast.finish(&t.pool).await;
}
