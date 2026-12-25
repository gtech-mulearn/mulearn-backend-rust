//! The signup form's place lists (`user-country/`, `user-state/`,
//! `user-zone/`), the email check and the LC contact lookup.

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::R;
use crate::common::{ACTIVE, PLAIN, Pending, TestApp, admin, assert_burst, pick, request, token};

/// `[{key: name}]` of `sql`'s names.
async fn names(t: &TestApp, sql: &str, arg: Option<&str>, key: &str) -> Value {
    let q = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_owned()));
    let q = match arg {
        Some(a) => q.bind(a.to_owned()),
        None => q,
    };
    let found = q.fetch_all(&t.pool).await.unwrap();
    Value::Array(found.into_iter().map(|n| json!({ key: n })).collect())
}

#[tokio::test]
async fn places_list_by_name_with_one_answer_shape() {
    let Some(t) = TestApp::start().await else { return };
    let countries = t.get(&format!("{R}/user-country/"), None).await;
    assert_eq!(countries.ok(), &names(&t, "SELECT name FROM country ORDER BY name, id", None, "country_name").await);
    let country: String = sqlx::query_scalar(
        "SELECT c.name FROM country c WHERE EXISTS (SELECT 1 FROM state s WHERE s.country_id = c.id) ORDER BY c.id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let states = t.get(&format!("{R}/user-state/?country={}", urlencode(&country)), None).await;
    let want = names(
        &t,
        "SELECT s.name FROM state s JOIN country c ON c.id = s.country_id WHERE c.name = ? ORDER BY s.name, s.id",
        Some(&country),
        "state_name",
    )
    .await;
    assert_eq!(states.ok(), &want);
    let state: String = sqlx::query_scalar(
        "SELECT s.name FROM state s WHERE EXISTS (SELECT 1 FROM zone z WHERE z.state_id = s.id) ORDER BY s.id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let zones = t.get(&format!("{R}/user-zone/?state={}", urlencode(&state)), None).await;
    let want = names(
        &t,
        "SELECT z.name FROM zone z JOIN state s ON s.id = z.state_id WHERE s.name = ? ORDER BY z.name, z.id",
        Some(&state),
        "zone_name",
    )
    .await;
    assert_eq!(zones.ok(), &want);
    // Nothing found answers 200 with an empty list and a message (W2-REG-17).
    for (path, text) in [
        ("user-state/?country=Nowhere-W4", "No country data available"),
        ("user-state/", "No country data available"),
        ("user-zone/?state=Nowhere-W4", "No state data available"),
        ("user-zone/", "No state data available"),
    ] {
        let res = t.get(&format!("{R}/{path}"), None).await;
        assert_eq!((res.ok(), res.general()), (&json!([]), Some(text)), "{path}");
    }
    let bare: Option<String> = sqlx::query_scalar(
        "SELECT c.name FROM country c WHERE NOT EXISTS (SELECT 1 FROM state s WHERE s.country_id = c.id)
         AND (SELECT COUNT(*) FROM country d WHERE d.name = c.name) = 1 ORDER BY c.id LIMIT 1",
    )
    .fetch_optional(&t.pool)
    .await
    .unwrap();
    if let Some(bare) = bare {
        let res = t.get(&format!("{R}/user-state/?country={}", urlencode(&bare)), None).await;
        assert_eq!((res.ok(), res.general()), (&json!([]), Some("No state data available for given country")));
    }
    assert_eq!(
        t.json("POST", &format!("{R}/user-country/"), None, &json!({})).await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
}

fn urlencode(text: &str) -> String {
    form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

#[tokio::test]
async fn the_email_check_counts_every_account_and_is_throttled() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let factor = pending.core().await.settings.throttle_factor;
    let t = pending.start().await;
    let path = format!("{R}/email-verification/");
    let post = |body: Value, ip: &'static str| {
        let req = request("POST", &path, None)
            .header("content-type", "application/json")
            .header("x-forwarded-for", ip)
            .body(Body::from(body.to_string()))
            .unwrap();
        t.call(req)
    };
    let (active, suspended): (String, Option<String>) = (
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT u.email FROM `user` u WHERE {ACTIVE} ORDER BY u.id LIMIT 1"
        )))
        .fetch_one(&t.pool)
        .await
        .unwrap(),
        sqlx::query_scalar("SELECT email FROM `user` WHERE suspended_at IS NOT NULL ORDER BY id LIMIT 1")
            .fetch_optional(&t.pool)
            .await
            .unwrap(),
    );
    for email in std::iter::once(active).chain(suspended) {
        let res = post(json!({"email": email}), "198.51.100.40").await;
        assert_eq!((res.ok(), res.general()), (&json!({"value": true}), Some("This email already exists")), "{email}");
    }
    for body in [json!({"email": "nobody-w4@example.invalid"}), json!({}), json!({"email": null})] {
        let res = post(body.clone(), "198.51.100.40").await;
        assert_eq!((res.ok(), res.general()), (&json!({"value": false}), Some("User email not exist")), "{body}");
    }

    // A burst from one client is refused (W2-REG-28); another client is not.
    let rate = accounts::lookups::EMAIL_RATE.times(factor);
    let start = std::time::Instant::now();
    let mut served = 0;
    let res = loop {
        let res = post(json!({"email": "nobody-w4@example.invalid"}), "198.51.100.41").await;
        if res.status != StatusCode::OK {
            break res;
        }
        served += 1;
        assert!(served <= rate.limit * 2, "never throttled after {served}");
    };
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert_burst(rate, served, start.elapsed());
    assert_eq!(post(json!({}), "198.51.100.42").await.status, StatusCode::OK);
}

#[tokio::test]
async fn the_lc_lookup_shows_others_only_to_admins_and_lc_report_holders() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let pool = pending.pool.clone();
    // Users with neither an Admin role nor a capability, whose muid fits in a header (the seed has
    // muids with letters such as `ñ`, which no HTTP client can send).
    let plain = format!(
        "{PLAIN} AND NOT EXISTS (SELECT 1 FROM dynamic_user d WHERE d.user_id = u.id) AND NOT u.muid REGEXP '[^ -~]'"
    );
    let learner = pick(&pool, &plain, 40).await;
    let holder = pick(&pool, &plain, 41).await;
    let target = pick(&pool, &plain, 42).await;
    sqlx::query(
        "INSERT INTO dynamic_user (id, type, user_id, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), 'LC Reports', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&holder.id)
    .bind(&holder.id)
    .bind(&holder.id)
    .execute(&pool)
    .await
    .unwrap();
    pending.core().await.django_cache.delete(&["dynamic_access:version"]).await;
    let t = pending.start().await;
    let path = format!("{R}/lc/user-validation/");
    let look = |who: Option<String>, muid: Option<&str>| {
        let mut req = request("POST", &path, who.as_deref());
        if let Some(m) = muid {
            req = req.header("muid", m);
        }
        t.call(req.body(Body::empty()).unwrap())
    };
    let (name, email, phone): (String, String, Option<String>) =
        sqlx::query_as("SELECT full_name, email, mobile FROM `user` WHERE id = ?")
            .bind(&target.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let card = json!({"id": target.id, "muid": target.muid, "name": name, "email": email, "phone": phone});
    let padded = format!("  {}  ", target.muid);
    assert_eq!(look(Some(token(&admin(&pool).await)), Some(&padded)).await.ok(), &card);
    assert_eq!(look(Some(token(&holder)), Some(&target.muid)).await.ok(), &card);
    assert_eq!(look(Some(token(&target)), Some(&target.muid)).await.ok(), &card, "one's own");
    look(Some(token(&learner)), Some(&target.muid)).await.assert_bad("Invalid muid");
    look(Some(token(&learner)), None).await.assert_bad("Invalid muid");
    look(Some(token(&learner)), Some("nobody@mulearn")).await.assert_bad("Invalid muid");
    assert_eq!(look(None, Some(&target.muid)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(t.get(&path, Some(&token(&learner))).await.status, StatusCode::METHOD_NOT_ALLOWED);
    sqlx::query("DELETE FROM dynamic_user WHERE type = 'LC Reports' AND user_id = ?")
        .bind(&holder.id)
        .execute(&pool)
        .await
        .unwrap();
}
