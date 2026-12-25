//! `POST dashboard/achievement/bulk-claim/`: the backend key, the date
//! range and the Celery job it queues. The queue keeps the messages of
//! earlier runs, so each check uses dates no earlier run used, and the
//! tests run one at a time (only this route queues the job).

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::{BACKEND_KEY, PLAIN, TestApp, admin, bodies, pick, request, token};

const PATH: &str = "dashboard/achievement/bulk-claim/";
const TASK: &str = "mu_celery.achievement_tasks.bulk_check_and_issue_achievements";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A day no earlier run is likely to have used, and the day after.
fn fresh() -> (String, String) {
    let n = i64::try_from(uuid::Uuid::new_v4().as_u128() % 60_000).unwrap();
    let from = chrono::NaiveDate::from_ymd_opt(1850, 1, 1).unwrap() + chrono::Duration::days(n);
    (from.to_string(), (from + chrono::Duration::days(1)).to_string())
}

/// A JSON `POST` with the key `key` and the login `login`.
async fn post(t: &TestApp, key: Option<&str>, login: Option<&str>, body: &str) -> crate::common::Res {
    let mut req = request("POST", PATH, login).header("content-type", "application/json");
    if let Some(key) = key {
        req = req.header("Api-Key", key);
    }
    t.call(req.body(Body::from(body.to_owned())).unwrap()).await
}

fn kwargs(from: &str, to: &str) -> Value {
    json!({"date_from_str": from, "date_to_str": to, "performed_by_id": null})
}

/// The queued job with these keyword arguments, if any.
async fn job(from: &str, to: &str) -> Option<Value> {
    bodies(TASK).await.into_iter().find(|b| b[1] == kwargs(from, to))
}

#[tokio::test]
async fn only_the_backend_key_queues_the_job() {
    let _serial = SERIAL.lock().await;
    let Some(t) = TestApp::start().await else { return };
    let learner = token(&pick(&t.pool, PLAIN, 3).await);
    let boss = token(&admin(&t.pool).await);
    let (from, to) = fresh();
    let body = json!({"date_from": from, "date_to": to}).to_string();
    let body = body.as_str();
    for key in [None, Some(""), Some("test-backend-ke"), Some("test-backend-key "), Some("test-protection-key")] {
        let anon = post(&t, key, None, body).await;
        assert_eq!(anon.status, StatusCode::UNAUTHORIZED, "{key:?}");
        assert_eq!(anon.headers["www-authenticate"], "Bearer realm=\"api\"");
        assert_eq!(
            anon.json,
            json!({"hasError": true, "statusCode": 401, "message": {"general": ["Authentication credentials were not provided."]}, "response": {}})
        );
        for login in [&learner, &boss] {
            let known = post(&t, key, Some(login), body).await;
            assert_eq!((known.status, &known.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(403)));
            assert_eq!(known.general(), Some("You do not have permission to perform this action."));
        }
    }
    assert_eq!(job(&from, &to).await, None, "nothing queued without the key");
    let res = post(&t, Some(BACKEND_KEY), Some("not-a-token"), body).await;
    assert_eq!((res.ok(), res.general()), (&json!({}), Some("Bulk sync job scheduled successfully.")));
    let queued = job(&from, &to).await.expect("queued");
    assert_eq!(queued[0], json!([]), "keyword arguments only");
    assert_eq!(t.get(PATH, None).await.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn the_range_defaults_to_yesterday_and_is_checked() {
    let _serial = SERIAL.lock().await;
    let Some(t) = TestApp::start().await else { return };
    let yesterday = (chrono::Utc::now().date_naive() - chrono::Duration::days(1)).to_string();
    let res = post(&t, Some(BACKEND_KEY), None, "").await;
    assert_eq!(res.general(), Some("Bulk sync job scheduled successfully."));
    let newest = bodies(TASK).await.into_iter().next().expect("queued");
    assert_eq!(newest[1], kwargs(&yesterday, &yesterday));
    // A datetime keeps its date: the job reads plain dates (W2-IGA-69).
    let (from, to) = fresh();
    let res = post(
        &t,
        Some(BACKEND_KEY),
        None,
        &json!({"date_from": format!("{from}T23:30:00+05:30"), "date_to": to}).to_string(),
    )
    .await;
    res.ok();
    assert!(job(&from, &to).await.is_some());
    let backwards = json!({"date_from": to, "date_to": from}).to_string();
    for (body, text) in [
        (backwards.as_str(), "Invalid date range: date_from cannot be after date_to."),
        (r#"{"date_from": "2001-3-6"}"#, "Invalid date format. Use ISO format (YYYY-MM-DD)."),
        (r#"{"date_to": ""}"#, "Invalid date format. Use ISO format (YYYY-MM-DD)."),
        (r#"{"date_to": 20010305}"#, "An unexpected error occurred."),
        (r#"{"date_from": null}"#, "An unexpected error occurred."),
        ("[1]", "An unexpected error occurred."),
        ("{", "An unexpected error occurred."),
    ] {
        post(&t, Some(BACKEND_KEY), None, body).await.assert_bad(text);
    }
    assert_eq!(job(&to, &from).await, None);
}

#[tokio::test]
async fn a_form_body_a_multipart_body_and_a_missing_broker() {
    let _serial = SERIAL.lock().await;
    let Some(t) = TestApp::start().await else { return };
    let (from, to) = fresh();
    let form = t.call(
        request("POST", PATH, None)
            .header("content-type", "application/x-www-form-urlencoded")
            .header("Api-Key", BACKEND_KEY)
            .body(Body::from(format!("date_from={from}&date_to={to}")))
            .unwrap(),
    );
    assert_eq!(form.await.general(), Some("Bulk sync job scheduled successfully."));
    assert!(job(&from, &to).await.is_some());
    // W2-IGA-71: no caller sends multipart, so it is refused by its type.
    let (from, to) = fresh();
    let parts = format!(
        "--b\r\nContent-Disposition: form-data; name=\"date_from\"\r\n\r\n{from}\r\n\
         --b\r\nContent-Disposition: form-data; name=\"date_to\"\r\n\r\n{to}\r\n--b--\r\n"
    );
    let multipart = t
        .call(
            request("POST", PATH, None)
                .header("content-type", "multipart/form-data; boundary=b")
                .header("Api-Key", BACKEND_KEY)
                .body(Body::from(parts))
                .unwrap(),
        )
        .await;
    assert_eq!(
        (multipart.status, &multipart.json["statusCode"], multipart.general()),
        (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            &json!(415),
            Some("Unsupported media type \"multipart/form-data\" in request.")
        )
    );
    assert_eq!(job(&from, &to).await, None, "nothing queued for a multipart body");
    let Some(pending) = crate::common::Pending::new(&[("MULEARN_RS_CELERY_BROKER", "redis://127.0.0.1:1/4")]).await
    else {
        return;
    };
    let down = pending.start().await;
    post(&down, Some(BACKEND_KEY), None, r#"{"date_from": "2001-04-03"}"#)
        .await
        .assert_bad("An unexpected error occurred.");
}
