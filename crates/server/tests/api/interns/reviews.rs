//! Monthly reviews on a stopped clock: the window, submit, the duplicate,
//! edits, and leave days that leave WFH out (F-Q7, W4-INT-20).

use axum::http::StatusCode;
use chrono::{Datelike, Duration, NaiveDate};
use interns::membership::Tenure;
use serde_json::json;
use sqlx::MySqlPool;

use super::{Cast, I, start_at, today};

/// The last day of the month after this one: always ahead, always in a
/// window.
fn month_end() -> NaiveDate {
    let t = today();
    let (y, m) = if t.month() >= 11 { (t.year() + 1, t.month() - 10) } else { (t.year(), t.month() + 2) };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap().pred_opt().unwrap()
}

/// An approved leave of account `i` over `[from, to]`.
async fn leave(pool: &MySqlPool, cast: &Cast, kind: &str, from: NaiveDate, to: NaiveDate) {
    sqlx::query(
        "INSERT INTO intern_leave_request (id, user_id, leave_type, start_date, end_date, duration_days, reason, status,
                                           created_at, updated_at, created_by, updated_by)
         VALUES (UUID(), ?, ?, ?, ?, ?, 'x', 'APPROVED', UTC_TIMESTAMP(), UTC_TIMESTAMP(), ?, ?)",
    )
    .bind(cast.id(0))
    .bind(kind)
    .bind(from)
    .bind(to)
    .bind((to - from).num_days() + 1)
    .bind(cast.id(0))
    .bind(cast.id(0))
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_review_is_sent_once_per_window_and_edited_while_open() {
    let end = month_end();
    let Some((t, core)) = start_at(end.and_hms_opt(6, 0, 0).unwrap()).await else { return };
    let mut cast = Cast::new(&t.pool, "mra", 1).await;
    let team = cast.team(&t.pool, true).await;
    let tenure = Tenure { join_date: today() - Duration::days(10), end_date: end + Duration::days(10) };
    cast.join_for(&t.pool, &core, 0, &team, false, tenure).await;
    let first = NaiveDate::from_ymd_opt(end.year(), end.month(), 1).unwrap();
    leave(&t.pool, &cast, "SICK", first + Duration::days(2), first + Duration::days(3)).await;
    leave(&t.pool, &cast, "WFH", first + Duration::days(5), first + Duration::days(7)).await;

    let prefill = t.get(&format!("{I}/monthly-reviews/prefill/"), Some(cast.tok(0))).await;
    let p = prefill.ok().clone();
    assert_eq!(
        (p["window_open"].clone(), p["leave_days"].clone(), p["existing_review"].clone()),
        (json!(true), json!(2), json!(null))
    );

    let path = format!("{I}/monthly-reviews/");
    let empty = t.json("POST", &path, Some(cast.tok(0)), &json!({"rating": 4})).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST, "{}", empty.json);
    let body = json!({"monthly_review": "A good month.", "rating": 4, "learnings": "Rust"});
    let res = t.json("POST", &path, Some(cast.tok(0)), &body).await;
    assert_eq!(res.general(), Some("Monthly review submitted successfully."), "{}", res.json);
    let id = res.response()["id"].as_str().unwrap().to_owned();
    assert_eq!((res.response()["status"].clone(), res.response()["leave_days"].clone()), (json!("PENDING"), json!(2)));
    let again = t.json("POST", &path, Some(cast.tok(0)), &body).await;
    let label = format!("{} {}", end.format("%B"), end.year());
    assert_eq!(
        (again.status.as_u16(), again.general()),
        (409, Some(format!("A review for {label} has already been submitted.").as_str()))
    );

    let edit = t.json("PATCH", &format!("{path}{id}/"), Some(cast.tok(0)), &json!({"rating": 5})).await;
    assert_eq!(edit.general(), Some("Monthly review updated successfully."), "{}", edit.json);
    let current = t.get(&format!("{path}current/"), Some(cast.tok(0))).await;
    let c = current.ok();
    assert_eq!((c["window"]["window_open"].clone(), c["review"]["id"].clone()), (json!(true), json!(id)));
    let one = t.get(&format!("{path}{id}/"), Some(cast.tok(0))).await;
    assert_eq!(one.ok()["id"], json!(id));
    let history = t.get(&format!("{path}history/"), Some(cast.tok(0))).await;
    assert_eq!(history.ok()["data"][0]["id"], json!(id));
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn a_closed_window_refuses_with_its_dates() {
    let end = month_end();
    let closed = end + Duration::days(5);
    let Some((t, core)) = start_at(closed.and_hms_opt(6, 0, 0).unwrap()).await else { return };
    let mut cast = Cast::new(&t.pool, "mrb", 1).await;
    let team = cast.team(&t.pool, true).await;
    let tenure = Tenure { join_date: today() - Duration::days(10), end_date: closed + Duration::days(10) };
    cast.join_for(&t.pool, &core, 0, &team, false, tenure).await;
    let res =
        t.json("POST", &format!("{I}/monthly-reviews/"), Some(cast.tok(0)), &json!({"monthly_review": "x"})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(res.response()["window"]["window_open"], json!(false));
    // The next window to open is the following month's.
    let next = interns::reviews::window::current(closed);
    let text = format!(
        "The monthly review window is closed. The {} review opens on {} and closes on {}.",
        next.label(),
        day(next.opens_on),
        day(next.closes_on)
    );
    assert_eq!(res.general(), Some(text.as_str()));
    assert_eq!(next.period_end.month(), closed.month());
    let current = t.get(&format!("{I}/monthly-reviews/current/"), Some(cast.tok(0))).await;
    assert_eq!(current.ok()["review"], json!(null));
    cast.finish(&t.pool).await;
}

/// Django's `%d %b %Y`.
pub fn day(d: NaiveDate) -> String {
    d.format("%d %b %Y").to_string()
}
