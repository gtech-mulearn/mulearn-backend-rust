//! Each test writes to its own user (offsets 500+ of the public users), far
//! from the users the read tests look at.

use axum::body::Body;
use serde_json::{Value, json};

use crate::common::{Fixture, PNG, PUBLIC, TestApp, pick, request, token};

const P: &str = "dashboard/profile";

fn mentions(res: &crate::common::Res, text: &str) -> bool {
    res.json.to_string().contains(text)
}

async fn wallet(t: &TestApp, user: &Fixture) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT CAST(karma AS SIGNED) FROM wallet WHERE user_id = ?")
        .bind(&user.id)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn account_edit_validates_then_saves() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 500).await;
    let tok = token(&user);
    let other_email: String = sqlx::query_scalar("SELECT email FROM `user` WHERE id <> ? ORDER BY id LIMIT 1")
        .bind(&user.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();

    let bad = t
        .json("PATCH", &format!("{P}/"), Some(&tok), &json!({"gender": "Robot", "email": "nope", "dob": "31-12-2001"}))
        .await;
    assert_eq!(bad.status, 400, "{}", bad.json);
    assert!(mentions(&bad, r#"\"Robot\" is not a valid choice."#), "{}", bad.json);
    assert!(mentions(&bad, "Enter a valid email address."));
    assert!(bad.response()["dob"].is_array());

    let taken = t.json("PATCH", &format!("{P}/"), Some(&tok), &json!({"email": other_email})).await;
    assert!(mentions(&taken, "user with this email already exists."), "{}", taken.json);

    let college: String =
        sqlx::query_scalar("SELECT id FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let wrong = t.json("PATCH", &format!("{P}/"), Some(&tok), &json!({"communities": [college]})).await;
    assert!(mentions(&wrong, "One or more communities are invalid"), "a college is not a community: {}", wrong.json);
    let missing = t.json("PATCH", &format!("{P}/"), Some(&tok), &json!({"district_id": "no-such-district"})).await;
    assert!(mentions(&missing, "object does not exist"), "{}", missing.json);

    let community: String =
        sqlx::query_scalar("SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id LIMIT 1")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let district: String = sqlx::query_scalar("SELECT id FROM district WHERE name NOT LIKE 'w1-%' ORDER BY id LIMIT 1")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let body = json!({
        "full_name": "  Rust Integration  ", "gender": "Female", "dob": "2001-02-03", "mobile": "",
        "district_id": district, "communities": [community, community],
    });
    let saved = t.json("PATCH", &format!("{P}/"), Some(&tok), &body).await;
    let view = saved.ok().clone();
    assert_eq!(view["full_name"], "Rust Integration");
    assert_eq!(view["gender"], "Female");
    assert_eq!(view["dob"], "2001-02-03");
    assert_eq!(view["mobile"], Value::Null, "an empty mobile is stored as NULL");
    assert_eq!(view["district"]["id"], district);
    assert_eq!(view["communities"], json!([community]));
    assert_eq!(t.get(&format!("{P}/"), Some(&tok)).await.ok(), &view);
    t.upstream.wait_for_hook(&format!("user-name<|=|>update<|=|>{}", user.id)).await;

    // Clearing optional fields.
    let cleared = t
        .json(
            "PATCH",
            &format!("{P}/"),
            Some(&tok),
            &json!({"gender": null, "dob": null, "district_id": null, "communities": []}),
        )
        .await;
    let cleared = cleared.ok();
    assert_eq!((cleared["gender"].clone(), cleared["district"].clone()), (Value::Null, Value::Null));
    assert_eq!(cleared["communities"], json!([]));
}

#[tokio::test]
async fn change_password_checks_the_current_one() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 501).await;
    let tok = token(&user);
    sqlx::query("UPDATE `user` SET password = ? WHERE id = ?")
        .bind(platform::password::make_with("old-pass-1", "testsalt", 1000))
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let path = format!("{P}/change-password/");

    let empty = t.json("POST", &path, Some(&tok), &json!({})).await;
    assert_eq!(empty.status, 400);
    assert!(
        empty.response()["current_password"].is_array() && empty.response()["password"].is_array(),
        "{}",
        empty.json
    );
    t.json("POST", &path, Some(&tok), &json!({"current_password": "wrong", "password": "new-pass-1"}))
        .await
        .assert_bad("Current Password is incorrect");

    // ADR 0014: a new password that is blank or shorter than 8 characters is refused.
    for (new, problem) in
        [("short", "Ensure this field has at least 8 characters."), ("         ", "This field may not be blank.")]
    {
        let refused =
            t.json("POST", &path, Some(&tok), &json!({"current_password": "old-pass-1", "password": new})).await;
        assert_eq!(refused.status, 400, "{}", refused.json);
        assert_eq!(refused.response()["password"][0], problem, "{}", refused.json);
    }

    // ADR 0014: the new password is stored exactly as typed, spaces included.
    let ok =
        t.json("POST", &path, Some(&tok), &json!({"current_password": "old-pass-1", "password": " new-pass-1 "})).await;
    assert_eq!(ok.general(), Some("New Password Saved Successfully"));
    let stored = stored_password(&t, &user.id).await;
    assert!(platform::password::check(" new-pass-1 ", &stored), "the new password is not trimmed");
    assert!(!platform::password::check("new-pass-1", &stored));
    assert!(stored.starts_with("pbkdf2_sha256$"));

    // A password set through Django was stored trimmed, so the trimmed form of
    // the current password is accepted when the exact one does not match.
    sqlx::query("UPDATE `user` SET password = ? WHERE id = ?")
        .bind(platform::password::make_with("old-pass-2", "testsalt", 1000))
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let padded =
        t.json("POST", &path, Some(&tok), &json!({"current_password": " old-pass-2 ", "password": "new-pass-2"})).await;
    assert_eq!(padded.general(), Some("New Password Saved Successfully"), "{}", padded.json);
    assert!(platform::password::check("new-pass-2", &stored_password(&t, &user.id).await));
}

async fn stored_password(t: &TestApp, id: &str) -> String {
    sqlx::query_scalar("SELECT password FROM `user` WHERE id = ?").bind(id).fetch_one(&t.pool).await.unwrap()
}

#[tokio::test]
async fn sharing_toggles_the_public_profile() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 502).await;
    let tok = token(&user);
    let path = format!("{P}/share-user-profile/");

    let off = t.json("PUT", &path, Some(&tok), &json!({"is_public": false})).await;
    assert_eq!(off.general(), Some("Embrace privacy, safeguard your profile."));
    t.get(&format!("{P}/user-profile/{}/", user.muid), None).await.assert_bad("Private Profile");

    let on = t.json("PUT", &path, Some(&tok), &json!({"is_public": "true"})).await;
    assert_eq!(on.general(), Some("Unleash your vibe, share your profile!"));
    t.get(&format!("{P}/user-profile/{}/", user.muid), None).await.ok();

    let bad = t.json("PUT", &path, Some(&tok), &json!({"is_public": "maybe"})).await;
    assert_eq!(bad.status, 400);
    assert!(bad.json["message"]["is_public"].is_array(), "{}", bad.json);

    // An unchecked checkbox in a form is false; an empty JSON body keeps the value.
    assert_eq!(t.form("PUT", &path, Some(&tok), "").await.general(), Some("Embrace privacy, safeguard your profile."));
    assert_eq!(
        t.json("PUT", &path, Some(&tok), &json!({})).await.general(),
        Some("Embrace privacy, safeguard your profile.")
    );
    t.json("PUT", &path, Some(&tok), &json!({"is_public": true})).await.ok();

    let no_settings = pick(
        &t.pool,
        "u.suspended_at IS NULL AND NOT EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id)",
        0,
    )
    .await;
    t.json("PUT", &path, Some(&token(&no_settings)), &json!({"is_public": true})).await.assert_bad("No data available");
}

#[tokio::test]
async fn socials_award_and_take_back_karma() {
    let Some(t) = TestApp::start().await else { return };
    let user =
        pick(&t.pool, &format!("{PUBLIC} AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)"), 503).await;
    let tok = token(&user);
    let path = format!("{P}/socials/edit/");

    t.json("PUT", &path, Some(&tok), &json!({"github": "", "medium": null})).await.ok();
    let before = wallet(&t, &user).await;
    let set = t.json("PUT", &path, Some(&tok), &json!({"github": " rust-it "})).await;
    assert_eq!(set.general(), Some("Socials Updated"));
    assert_eq!(wallet(&t, &user).await, before + 20);
    let log: String = sqlx::query_scalar(
        "SELECT k.id FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
         WHERE k.user_id = ? AND t.hashtag = '#social_github'",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    t.upstream.wait_for_hook(&format!("karma-info<|=|>update<|=|>{log}")).await;
    assert_eq!(t.get(&format!("{P}/socials/"), Some(&tok)).await.ok()["github"], "rust-it");

    // Changing a filled account is not a new award; clearing it takes the karma back.
    t.json("PUT", &path, Some(&tok), &json!({"github": "rust-it-2"})).await.ok();
    assert_eq!(wallet(&t, &user).await, before + 20);
    t.json("PUT", &path, Some(&tok), &json!({"github": ""})).await.ok();
    assert_eq!(wallet(&t, &user).await, before);

    let long = t.json("PUT", &path, Some(&tok), &json!({"github": "x".repeat(61), "linkedin": "y".repeat(255)})).await;
    assert_eq!(long.status, 400);
    assert!(long.response()["github"].is_array() && long.response()["linkedin"].is_null(), "{}", long.json);

    let fresh =
        pick(&t.pool, "u.suspended_at IS NULL AND NOT EXISTS (SELECT 1 FROM socials s WHERE s.user_id = u.id)", 0)
            .await;
    assert_eq!(t.get(&format!("{P}/socials/"), Some(&token(&fresh))).await.ok()["github"], "", "no row: empty strings");
    t.json("PUT", &path, Some(&token(&fresh)), &json!({"behance": "me"})).await.ok();
    assert_eq!(t.get(&format!("{P}/socials/"), Some(&token(&fresh))).await.ok()["behance"], "me");
}

#[tokio::test]
async fn interest_groups_are_replaced_in_one_transaction() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 504).await;
    let tok = token(&user);
    let path = format!("{P}/ig-edit/");
    let igs: Vec<(String, String)> = sqlx::query_as("SELECT id, name FROM interest_group ORDER BY name, id LIMIT 2")
        .fetch_all(&t.pool)
        .await
        .unwrap();
    let ids: Vec<&str> = igs.iter().map(|(id, _)| id.as_str()).collect();

    let saved = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": ids})).await;
    assert_eq!(saved.general(), Some("Interest Group edited successfully"));
    let listed = t.get(&path, Some(&tok)).await;
    let expected: Vec<Value> = igs.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    assert_eq!(listed.ok(), &json!(expected));
    t.upstream.wait_for_hook(&format!("user<|=|>update<|=|>{}", user.id)).await;
    let levels: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_ig_lvl_link WHERE user_id = ? AND ig_id IN (?, ?)")
        .bind(&user.id)
        .bind(ids[0])
        .bind(ids[1])
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(levels, 2, "new groups start at level 1");

    let dup = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": [ids[0], ids[0]]})).await;
    assert!(mentions(&dup, "Duplicate interest groups are not allowed"), "{}", dup.json);
    let unknown =
        t.json("PATCH", &path, Some(&tok), &json!({"interest_group": [uuid::Uuid::new_v4().to_string()]})).await;
    assert!(mentions(&unknown, "One or more interest groups are invalid"));
    let not_uuid = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": ["x", ids[0]]})).await;
    assert!(not_uuid.response()["interest_group"]["0"].is_array(), "{}", not_uuid.json);
    let many: Vec<String> = (0..20).map(|_| uuid::Uuid::new_v4().to_string()).collect();
    let too_many = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": many})).await;
    assert!(mentions(&too_many, "Cannot select more than"), "{}", too_many.json);
    let required = t.json("PATCH", &path, Some(&tok), &json!({})).await;
    assert!(mentions(&required, "This field is required."));

    let cleared = t.json("PATCH", &path, Some(&tok), &json!({"interest_group": []})).await;
    cleared.ok();
    assert_eq!(t.get(&path, Some(&tok)).await.ok(), &json!([]));
}

/// B23: ig-edit grants and removes interest-group member labels only, and
/// leaves every other role link as it was.
#[tokio::test]
async fn interest_groups_only_touch_member_label_roles() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 520).await;
    let tok = token(&user);
    let path = format!("{P}/ig-edit/");
    let fixed = "Lead Enabler";
    // Sorts after the first seeded groups by id and by name, so other tests never pick it.
    let lookalike = "ffffffff-ffff-4fff-8fff-0000000000b2";
    drop_role(&t, &user.id, fixed).await; // left over by an interrupted run
    sqlx::query(
        "INSERT INTO interest_group (id, name, code, category, updated_by, updated_at, created_by, created_at, status)
         SELECT ?, ?, 'B23', 'coder', u.id, UTC_TIMESTAMP(), u.id, UTC_TIMESTAMP(), 'active' FROM user u WHERE u.id = ?
         ON DUPLICATE KEY UPDATE name = ?",
    )
    .bind(lookalike)
    .bind(fixed)
    .bind(&user.id)
    .bind(fixed)
    .execute(&t.pool)
    .await
    .unwrap();
    let (real, label): (String, String) =
        sqlx::query_as("SELECT id, name FROM interest_group WHERE id <> ? ORDER BY name, id LIMIT 1")
            .bind(lookalike)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let held = |title: String| {
        let pool = t.pool.clone();
        let id = user.id.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?",
            )
            .bind(id)
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    let redis = redis::Client::open("redis://127.0.0.1:6390/1")
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .expect("Django's Redis on 6390");
    let version_key = format!(":1:verified_roles:version:{}", user.id.to_lowercase().replace('-', ""));
    let version = |mut conn: redis::aio::MultiplexedConnection| {
        let key = version_key.clone();
        async move { redis::cmd("GET").arg(key).query_async::<Option<i64>>(&mut conn).await.unwrap() }
    };
    let before = version(redis.clone()).await;

    t.json("PATCH", &path, Some(&tok), &json!({"interest_group": [&real, lookalike]})).await.ok();
    assert_eq!(held(label.clone()).await, 1, "the member label is granted (reseed mu_test if this fails)");
    let after = version(redis.clone()).await;
    assert!(after.is_some() && after != before, "Django's role cache is told: {before:?} -> {after:?}");
    assert_eq!(held(fixed.to_owned()).await, 0, "a group named like a fixed role grants nothing");

    // The user now really holds the fixed role; clearing the groups keeps it.
    let granted = sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
         SELECT UUID(), ?, r.id, 1, ?, UTC_TIMESTAMP(), 1, 0 FROM role r WHERE r.title = ?",
    )
    .bind(&user.id)
    .bind(&user.id)
    .bind(fixed)
    .execute(&t.pool)
    .await
    .unwrap();
    assert_eq!(granted.rows_affected(), 1, "mu_test has a {fixed} role");
    t.json("PATCH", &path, Some(&tok), &json!({"interest_group": []})).await.ok();
    assert_eq!(held(label).await, 0, "the member label goes with the group");
    assert_eq!(held(fixed.to_owned()).await, 1, "a role that is not a member label stays");

    drop_role(&t, &user.id, fixed).await;
}

async fn drop_role(t: &TestApp, user: &str, title: &str) {
    sqlx::query("DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?")
        .bind(user)
        .bind(title)
        .execute(&t.pool)
        .await
        .unwrap();
}

fn multipart(name: &str, filename: Option<&str>, content_type: &str, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = "mulearn-rs-boundary";
    let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"").into_bytes();
    if let Some(f) = filename {
        body.extend(format!("; filename=\"{f}\"").bytes());
    }
    body.extend(format!("\r\nContent-Type: {content_type}\r\n\r\n").bytes());
    body.extend(data);
    body.extend(format!("\r\n--{boundary}--\r\n").bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[tokio::test]
async fn cover_pictures_are_validated_and_replaced() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 505).await;
    let tok = token(&user);
    let path = format!("{P}/cover-pic/");
    let upload = |ct: String, body: Vec<u8>| {
        request("POST", &path, Some(&tok)).header("content-type", ct).body(Body::from(body)).unwrap()
    };

    t.json("POST", &path, Some(&tok), &json!({})).await.assert_bad("No cover image provided");
    let (ct, body) = multipart("other", Some("a.png"), "image/png", PNG);
    t.call(upload(ct, body)).await.assert_bad("No cover image provided");
    let (ct, body) = multipart("cover", Some("a.txt"), "text/plain", b"hello");
    t.call(upload(ct, body)).await.assert_bad("Expected an image file");
    let (ct, body) = multipart("cover", Some("a.png"), "image/png", b"not really a png");
    t.call(upload(ct, body)).await.assert_bad("Expected an image file");

    let (ct, body) = multipart("cover", Some("a.png"), "image/png", PNG);
    let url = format!("http://media.test/muback-media/user/cover/{}.png", user.id);
    assert_eq!(t.call(upload(ct.clone(), body.clone())).await.ok()["cover_pic"], url);
    assert_eq!(std::fs::read(t.media.join(format!("user/cover/{}.png", user.id))).unwrap(), PNG);
    assert_eq!(t.call(upload(ct, body)).await.ok()["cover_pic"], url, "a second upload replaces the file");
    assert_eq!(t.get(&path, Some(&tok)).await.ok()["cover_pic"], url);

    let removed = t.call(request("DELETE", &path, Some(&tok)).body(Body::empty()).unwrap()).await;
    assert_eq!(removed.general(), Some("Cover image removed successfully"));
    t.call(request("DELETE", &path, Some(&tok)).body(Body::empty()).unwrap()).await.assert_bad("No cover image found");
    assert_eq!(t.get(&path, Some(&tok)).await.ok()["cover_pic"], Value::Null);
}

#[tokio::test]
async fn account_edit_rejects_each_bad_field_like_drf() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 506).await;
    let tok = token(&user);
    let path = format!("{P}/");
    let field = |res: &crate::common::Res, name: &str, text: &str| {
        assert_eq!(res.status, 400, "{}", res.json);
        let msgs = res.response()[name].to_string();
        assert!(msgs.contains(text), "{name}: wanted {text:?} in {}", res.json);
    };
    field(
        &t.json("PATCH", &path, Some(&tok), &json!({"full_name": "x".repeat(151)})).await,
        "full_name",
        "no more than 150",
    );
    field(&t.json("PATCH", &path, Some(&tok), &json!({"email": ["a@b.c"]})).await, "email", "Not a valid string.");
    let long = format!("{}@mulearn.test", "a".repeat(200));
    field(&t.json("PATCH", &path, Some(&tok), &json!({"email": long})).await, "email", "no more than 200 characters");
    field(
        &t.json("PATCH", &path, Some(&tok), &json!({"mobile": "1234567890123456"})).await,
        "mobile",
        "no more than 15 characters",
    );
    field(&t.json("PATCH", &path, Some(&tok), &json!({"mobile": {"n": 1}})).await, "mobile", "Not a valid string.");
    field(
        &t.json("PATCH", &path, Some(&tok), &json!({"gender": true})).await,
        "gender",
        r#"\"True\" is not a valid choice."#,
    );
    field(&t.json("PATCH", &path, Some(&tok), &json!({"gender": 7})).await, "gender", "is not a valid choice.");
    field(&t.json("PATCH", &path, Some(&tok), &json!({"communities": "x"})).await, "communities", "Expected a list");
    field(
        &t.json("PATCH", &path, Some(&tok), &json!({"communities": [1]})).await,
        "communities",
        "One or more communities are invalid",
    );
    field(&t.json("PATCH", &path, Some(&tok), &json!({"district_id": 5})).await, "district_id", r#"Invalid pk \"5\""#);
    // A list or dict is looked up as Python prints it (Django 4.2, DRF 3.14).
    field(
        &t.json("PATCH", &path, Some(&tok), &json!({"district_id": [1]})).await,
        "district_id",
        r#"Invalid pk \"[1]\""#,
    );
    field(
        &t.json("PATCH", &path, Some(&tok), &json!({"district_id": {"a": 1}})).await,
        "district_id",
        r#"Invalid pk \"{'a': 1}\""#,
    );
    field(&t.json("PATCH", &path, Some(&tok), &json!({"district_id": false})).await, "district_id", "received bool.");

    let other: Option<String> =
        sqlx::query_scalar("SELECT mobile FROM `user` WHERE mobile IS NOT NULL AND mobile <> '' AND id <> ? LIMIT 1")
            .bind(&user.id)
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    if let Some(mobile) = other {
        field(
            &t.json("PATCH", &path, Some(&tok), &json!({"mobile": mobile})).await,
            "mobile",
            "user with this mobile already exists.",
        );
    }
    let mine = t.json("PATCH", &path, Some(&tok), &json!({"mobile": "8123450506", "gender": ""})).await;
    assert_eq!((mine.ok()["mobile"].clone(), mine.response()["gender"].clone()), (json!("8123450506"), json!("")));
    // A form sends `communities=` as `[""]`: Django tried to link org id ""
    // (an integrity error); here it is an invalid community.
    let blank = t.form("PATCH", &path, Some(&tok), "full_name=Form+Name&communities=").await;
    field(&blank, "communities", "One or more communities are invalid");
    let form = t.form("PATCH", &path, Some(&tok), "full_name=Form+Name").await;
    assert_eq!(form.ok()["full_name"], "Form Name");
}

#[tokio::test]
async fn oversized_covers_are_refused() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 507).await;
    let mut big = PNG.to_vec();
    big.resize(5 * 1024 * 1024 + 1, 0);
    let (ct, body) = multipart("cover", Some("big.png"), "image/png", &big);
    let req = request("POST", &format!("{P}/cover-pic/"), Some(&token(&user)))
        .header("content-type", ct)
        .body(Body::from(body))
        .unwrap();
    t.call(req).await.assert_bad("Cover image must be under 5 MB");
    for (name, bytes) in
        [("a.jpg", &b"\xFF\xD8\xFFjpeg"[..]), ("a.gif", b"GIF89a.."), ("a.webp", b"RIFF\0\0\0\0WEBPVP8 ")]
    {
        let (ct, body) = multipart("cover", Some(name), "image/x", bytes);
        let req = request("POST", &format!("{P}/cover-pic/"), Some(&token(&user)))
            .header("content-type", ct)
            .body(Body::from(body))
            .unwrap();
        t.call(req).await.ok();
    }
}

#[tokio::test]
async fn interest_groups_save_when_the_django_cache_is_down() {
    let Some(pending) =
        crate::common::Pending::new(&[("MULEARN_RS_DJANGO_CACHE_REDIS", "redis://127.0.0.1:1/1")]).await
    else {
        return;
    };
    let t = pending.start().await;
    let user = pick(&t.pool, PUBLIC, 508).await;
    let ig: String =
        sqlx::query_scalar("SELECT id FROM interest_group ORDER BY id LIMIT 1").fetch_one(&t.pool).await.unwrap();
    let res = t.json("PATCH", &format!("{P}/ig-edit/"), Some(&token(&user)), &json!({"interest_group": [ig]})).await;
    assert_eq!(res.general(), Some("Interest Group edited successfully"));
}
