use serde_json::{Value, json};

use crate::common::{ON_BOARD, PUBLIC, Pending, TestApp, pick, put_picture, sign, token};

const P: &str = "dashboard/profile";

#[tokio::test]
async fn public_and_own_profiles_agree() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let user = pick(&pending.pool, &format!("{ON_BOARD} AND {PUBLIC}"), 3).await;
    put_picture(&pending.media, "profile", &user.id);
    put_picture(&pending.media, "cover", &user.id);
    let t = pending.start().await;

    let public = t.get(&format!("{P}/user-profile/{}/", user.muid), None).await;
    let p = public.ok().clone();
    assert_eq!(p["id"], user.id);
    assert_eq!(p["muid"], user.muid);
    assert!(p["rank"].is_u64(), "an on-board student has a rank: {p}");
    assert!(p["roles"].as_array().unwrap().iter().any(|r| r == "Student"));
    assert!(p["college_id"].is_string());
    assert!(p["karma_distribution"].is_object() || p["karma_distribution"].is_array());
    assert!(p["percentile"].is_number() || p["percentile"].is_string());
    assert_eq!(p["profile_pic"], format!("http://media.test/muback-media/user/profile/{}.png", user.id));
    assert_eq!(p["cover_pic"], format!("http://media.test/muback-media/user/cover/{}.png", user.id));
    assert_eq!(p["is_public"], true);

    let own = t.get(&format!("{P}/user-profile/"), Some(&token(&user))).await;
    assert_eq!(own.ok(), &p, "own and public views of a public profile are the same");

    let private = pick(
        &t.pool,
        "u.suspended_at IS NULL AND u.suspended_by IS NULL
        AND EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 0)",
        0,
    )
    .await;
    t.get(&format!("{P}/user-profile/{}/", private.muid), None).await.assert_bad("Private Profile");
    assert_eq!(t.get(&format!("{P}/user-profile/"), Some(&token(&private))).await.ok()["is_public"], false);
    t.get(&format!("{P}/user-profile/nobody@mulearn/"), None).await.assert_bad("Invalid muid");

    let suspended = pick(&t.pool, "u.suspended_at IS NOT NULL", 0).await;
    t.get(&format!("{P}/user-profile/{}/", suspended.muid), None).await.assert_bad("Invalid muid");
}

#[tokio::test]
async fn tokens_are_checked_like_django() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 5).await;
    let path = format!("{P}/user-profile/");
    let refused = |res: &crate::common::Res, text: &str| {
        assert_eq!(res.status, 403, "{}", res.json);
        assert_eq!(res.json["statusCode"], 1000, "the client refreshes on 1000");
        assert_eq!(res.general(), Some(text));
    };
    refused(&t.get(&path, None).await, "Invalid token header");
    let empty = t
        .call(
            crate::common::request("GET", &path, None)
                .header("authorization", "Bearer")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
    refused(&empty, "Empty Token");

    let base = |patch: Value| {
        let mut claims = json!({
            "id": user.id, "muid": user.muid, "roles": [], "tokenType": "access",
            "expiry": (chrono::Utc::now() + chrono::Duration::hours(1)).format("%Y-%m-%d %H:%M:%S+00:00").to_string(),
        });
        for (k, v) in patch.as_object().unwrap() {
            claims[k] = v.clone();
        }
        sign(&claims)
    };
    let invalid = "Token Expired or Invalid";
    refused(&t.get(&path, Some(&base(json!({"expiry": "2020-01-01 00:00:00+00:00"})))).await, invalid);
    refused(&t.get(&path, Some(&base(json!({"tokenType": "refresh"})))).await, invalid);
    refused(&t.get(&path, Some(&base(json!({"exp": 1})))).await, invalid);
    refused(&t.get(&path, Some(&base(json!({"id": "no-such-user"})))).await, invalid);
    let forged = format!("{}x", token(&user));
    refused(&t.get(&path, Some(&forged)).await, invalid);

    let suspended = pick(&t.pool, "u.suspended_at IS NOT NULL", 1).await;
    refused(&t.get(&path, Some(&token(&suspended))).await, invalid);
    // The account state is cached: the same token is refused again without a query.
    refused(&t.get(&path, Some(&token(&suspended))).await, invalid);

    t.get(&path, Some(&token(&user))).await.ok();
}

#[tokio::test]
async fn logs_levels_socials_and_badges() {
    let Some(t) = TestApp::start().await else { return };
    let user: (String, String) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT u.id, u.muid FROM `user` u WHERE {PUBLIC}
           AND EXISTS (SELECT 1 FROM karma_activity_log k WHERE k.user_id = u.id AND k.appraiser_approved = 1)
           AND EXISTS (SELECT 1 FROM user_lvl_link l WHERE l.user_id = u.id)
         ORDER BY u.id LIMIT 1 OFFSET 2"
    )))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let user = crate::common::Fixture { id: user.0, muid: user.1 };
    let tok = token(&user);

    let log = t.get(&format!("{P}/user-log/{}/", user.muid), None).await;
    let rows = log.ok().as_array().unwrap().clone();
    assert_ne!(rows.len(), 0);
    let keys: Vec<&String> = rows[0].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["task_name", "karma", "created_date"]);
    assert_eq!(t.get(&format!("{P}/user-log/"), Some(&tok)).await.ok().as_array().unwrap().len(), rows.len());

    let levels = t.get(&format!("{P}/get-user-levels/{}/", user.muid), None).await;
    let levels = levels.ok().clone();
    assert!(levels.as_array().is_some_and(|l| !l.is_empty()), "{levels}");
    assert_eq!(t.get(&format!("{P}/get-user-levels/"), Some(&tok)).await.ok(), &levels);

    let feed = t.get(&format!("{P}/user-level-feed/"), Some(&tok)).await;
    assert!(feed.ok()["level_order"].as_i64().unwrap() >= 1);
    let no_level = pick(
        &t.pool,
        "u.suspended_at IS NULL AND NOT EXISTS (SELECT 1 FROM user_lvl_link l WHERE l.user_id = u.id)",
        0,
    )
    .await;
    assert_eq!(t.get(&format!("{P}/user-level-feed/"), Some(&token(&no_level))).await.ok()["level_order"], 0);

    let socials = t.get(&format!("{P}/socials/{}/", user.muid), None).await;
    let keys: Vec<&String> = socials.ok().as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 9);
    assert_eq!(t.get(&format!("{P}/socials/"), Some(&tok)).await.ok(), socials.response());

    let badges = t.get(&format!("{P}/badges/{}", user.muid), None).await;
    assert!(badges.ok()["completed_tasks"].is_array());
    let bad = t.get(&format!("{P}/badges/nobody@mulearn"), None).await;
    assert_eq!(bad.status, 400);
    assert_eq!(bad.response(), "The given muid seems to be invalid");

    let account = t.get(&format!("{P}/"), Some(&tok)).await;
    let keys: Vec<&String> = account.ok().as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["full_name", "email", "mobile", "gender", "dob", "graduation_year", "communities", "district", "department"]
    );

    let cover = t.get(&format!("{P}/cover-pic/"), Some(&tok)).await;
    assert_eq!(cover.ok()["cover_pic"], Value::Null);
}

#[tokio::test]
async fn karma_feed_is_cached_per_month() {
    let Some(t) = TestApp::start().await else { return };
    let a = t.get(&format!("{P}/karma-feed/"), None).await;
    assert!(a.ok().is_object(), "{}", a.json);
    let b = t.get(&format!("{P}/karma-feed/"), None).await;
    assert_eq!(a.bytes, b.bytes);
}
