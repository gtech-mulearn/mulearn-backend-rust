//! The caller's own data: `info/`, `preferences/` and `profile/update/`.

use axum::body::Body;
use serde_json::{Value, json};

use super::{U, bare, lock, strip};
use crate::common::{
    PNG, Pending, TestApp, adding_accounts, drop_account, grant, multipart, request, throwaway, token,
};

const KIND: &str = "W2U Test Kind";

#[tokio::test]
async fn info_shows_every_role_and_only_verified_capabilities() {
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let _lock = lock().await;
    let user = bare(&t.pool, 0).await;
    let tok = token(&user);
    let path = format!("{U}/info/");
    for (table, column) in [("user_domains", "domain_name"), ("user_endgoals", "endgoal_name")] {
        for name in ["b first", "a second"] {
            let sql = format!(
                "INSERT INTO {table} (id, user_id, {column}, created_at, updated_at)
                 VALUES (UUID(), ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&user.id).bind(name).execute(&t.pool).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    }
    // A pending Company request and a capability granted to that role.
    grant(&t.pool, &user, "Company", false, true).await;
    sqlx::query(
        "INSERT INTO dynamic_role (id, type, role, updated_by, updated_at, created_by, created_at)
         SELECT UUID(), ?, id, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP() FROM role WHERE title = 'Company'",
    )
    .bind(KIND)
    .bind(&user.id)
    .bind(&user.id)
    .execute(&t.pool)
    .await
    .unwrap();

    let body = t.get(&path, Some(&tok)).await.ok().clone();
    assert_eq!(body["muid"], user.muid);
    assert_eq!(body["roles"], json!(["Company"]), "pending links are listed");
    assert_eq!(body["dynamic_type"], json!([]), "a pending role grants nothing");
    assert_eq!(body["company"], Value::Null);
    assert_eq!(body["profile_pic"], Value::Null);
    let joined = body["joined"].as_str().unwrap();
    assert!(joined.ends_with("+00:00") && joined.as_bytes()[10] == b' ', "Python str(): {joined}");
    let domains: Vec<&str> = body["user_domains"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(domains.len(), 2);
    assert_eq!(body["user_endgoals"].as_array().unwrap().len(), 2);
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys.len(), 17, "{keys:?}");

    // Verified: the capability and the company appear.
    sqlx::query("UPDATE user_role_link SET verified = 1 WHERE user_id = ?")
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let org: String = sqlx::query_scalar("SELECT id FROM organization WHERE org_type = 'Company' ORDER BY id LIMIT 1")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
         VALUES (UUID(), ?, ?, 1, ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(&org)
    .bind(&user.id)
    .execute(&t.pool)
    .await
    .unwrap();
    core.django_cache.delete(&["dynamic_access:version"]).await;
    core.permissions.invalidate(&user.id).await;
    let title: String =
        sqlx::query_scalar("SELECT title FROM organization WHERE id = ?").bind(&org).fetch_one(&t.pool).await.unwrap();
    let body = t.get(&path, Some(&tok)).await.ok().clone();
    assert_eq!(body["company"], title);
    assert!(body["dynamic_type"].as_array().unwrap().contains(&json!(KIND)), "{body}");

    sqlx::query("DELETE FROM dynamic_role WHERE type = ?").bind(KIND).execute(&t.pool).await.unwrap();
    for table in ["user_domains", "user_endgoals"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE user_id = ?")))
            .bind(&user.id)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    strip(&t.pool, &user).await;
}

#[tokio::test]
async fn preferences_take_only_booleans() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let user = bare(&t.pool, 1).await;
    let tok = token(&user);
    let path = format!("{U}/preferences/");
    let before = t.get(&path, Some(&tok)).await.ok().clone();
    let set = |work: bool, gig: Value| json!({"interested_in_work": work, "interested_in_gig_work": gig});

    let res = t.json("PATCH", &path, Some(&tok), &set(true, json!("yes"))).await;
    assert_eq!(res.general(), Some("Preferences updated successfully"));
    let after = t.get(&path, Some(&tok)).await.ok().clone();
    assert_eq!(after["interested_in_work"], true);
    assert_eq!(after["interested_in_gig_work"], before["interested_in_gig_work"], "a string is ignored");
    t.json("PATCH", &path, Some(&tok), &json!({})).await.ok();
    assert_eq!(t.get(&path, Some(&tok)).await.ok(), &after, "an empty body changes nothing");
    t.json("PATCH", &path, Some(&tok), &set(false, json!(true))).await.ok();
    let both = t.get(&path, Some(&tok)).await.ok().clone();
    assert_eq!(
        (&both["interested_in_work"], &both["interested_in_gig_work"]),
        (&json!(false), &json!(true)),
        "both flags"
    );

    let (work, gig) = (before["interested_in_work"].as_bool(), before["interested_in_gig_work"].as_bool());
    sqlx::query("UPDATE `user` SET interested_in_work = ?, interested_in_gig_work = ? WHERE id = ?")
        .bind(work)
        .bind(gig)
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    assert_eq!(t.get(&path, None).await.status, 403, "login only");
}

#[tokio::test]
async fn the_profile_picture_is_an_image_of_the_caller() {
    let Some(t) = TestApp::start().await else { return };
    let user = bare(&t.pool, 2).await;
    let tok = token(&user);
    let path = format!("{U}/profile/update/");
    let upload = |name: &str, ct: &str, bytes: &[u8]| {
        let (ct_header, body) = multipart(name, Some("a.png"), ct, bytes);
        request("POST", &path, Some(&tok)).header("content-type", ct_header).body(Body::from(body)).unwrap()
    };
    t.call(upload("other", "image/png", PNG)).await.assert_bad("No profile picture");
    t.call(upload("profile", "text/plain", PNG)).await.assert_bad("Expected an image");
    t.call(upload("profile", "image/png", b"<svg/>")).await.assert_bad("Expected an image");
    let mut big = PNG.to_vec();
    big.resize(5 * 1024 * 1024 + 1, 0);
    t.call(upload("profile", "image/png", &big)).await.assert_bad("Profile picture must be under 5 MB");

    let res = t.call(upload("profile", "image/png", PNG)).await;
    let url = format!("http://media.test/muback-media/user/profile/{}.png", user.id);
    assert_eq!(res.ok(), &json!({"user_id": user.id, "profile_pic": url}));
    assert_eq!(std::fs::read(t.media.join(format!("user/profile/{}.png", user.id))).unwrap(), PNG);
    assert_eq!(t.get(&format!("{U}/info/"), Some(&tok)).await.ok()["profile_pic"], url);

    let synced = t.call(request("PATCH", &path, Some(&tok)).body(Body::empty()).unwrap()).await;
    assert_eq!(synced.general(), Some("Successfully updated"));

    // An erasure that wins the row is never undone by an upload (W2-USR-36).
    let _adding = adding_accounts().await;
    let gone = throwaway(&t.pool, "picture").await;
    let (ct, body) = multipart("profile", Some("a.png"), "image/png", PNG);
    let req = request("POST", &path, Some(&token(&gone))).header("content-type", ct).body(Body::from(body)).unwrap();
    let res = t.behind_user_lock(&gone.id, true, req).await;
    let stored = t.media.join(format!("user/profile/{}.png", gone.id)).exists();
    drop_account(&t.pool, &gone).await;
    res.assert_bad(users::info::NO_USER);
    assert!(!stored, "no picture after the erasure");
}
