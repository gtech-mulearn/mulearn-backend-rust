//! Profile cards and sharing: `share-user-profile/` (and its QR code),
//! `qrcode-get/`, `rank/`, `permute/`, `userterm-approved/` and
//! `user-preferences/`.

use axum::http::StatusCode;
use platform::qr::{Ecc, QrCode};
use serde_json::{Value, json};

use crate::common::{ON_BOARD, PUBLIC, Pending, TestApp, pick, put_picture, token};

const P: &str = "dashboard/profile";

/// Active users with a private profile.
const PRIVATE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 0)
    AND NOT EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 1)";
/// Active users without a settings row.
const NO_SETTINGS: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL AND NOT EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id)";

fn png_of(url: &str) -> Vec<u8> {
    QrCode::encode(url.as_bytes(), Ecc::Medium).unwrap().png(10, 4)
}

#[tokio::test]
async fn sharing_links_and_qr_codes_follow_the_profile_setting() {
    let Some(pending) = Pending::new(&[]).await else { return };
    let fr = pending.core().await.settings.fr_domain_name.clone();
    let pool = pending.pool.clone();
    let me = pick(&pool, PUBLIC, 610).await;
    let other = pick(&pool, PUBLIC, 611).await;
    let private = pick(&pool, PRIVATE, 2).await;
    put_picture(&pending.media, "profile", &other.id);
    let t = pending.start().await;
    let tok = token(&me);

    let own = t.get(&format!("{P}/share-user-profile/"), Some(&tok)).await;
    assert_eq!(own.ok(), &json!({"is_public": true, "profile_url": format!("{fr}/profile/{}", me.muid)}));
    assert_eq!(t.get(&format!("{P}/share-user-profile/"), None).await.status, StatusCode::FORBIDDEN);

    let qr = |id: &str, tok: String| {
        let t = &t;
        let path = format!("{P}/share-user-profile/{id}/");
        async move { t.get(&path, Some(&tok)).await }
    };
    let code = qr(&other.id, tok.clone()).await;
    assert_eq!((code.status, &code.headers["content-type"]), (StatusCode::OK, &"image/png".parse().unwrap()));
    assert_eq!(code.bytes.to_vec(), png_of(&format!("{fr}/profile/{}", other.muid)), "the target's link (B9)");
    qr(&private.id, tok.clone()).await.assert_bad("Private Profile");
    let mine = qr(&private.id, token(&private)).await;
    assert_eq!(mine.bytes.to_vec(), png_of(&format!("{fr}/profile/{}", private.muid)), "always one's own");
    let hidden = t.get(&format!("{P}/share-user-profile/"), Some(&token(&private))).await;
    assert_eq!(hidden.ok()["is_public"], json!(false), "a private profile says so");
    qr("00000000-0000-0000-0000-000000000000", tok.clone()).await.assert_bad("Invalid muid");

    let put = |id: &str, body: Value| {
        let t = &t;
        let (path, tok) = (format!("{P}/share-user-profile/{id}/"), tok.clone());
        async move { t.json("PUT", &path, Some(&tok), &body).await }
    };
    let theirs = put(&other.id, json!({"is_public": false})).await;
    assert_eq!(
        (theirs.status, theirs.general()),
        (StatusCode::FORBIDDEN, Some("You can only change your own profile's sharing."))
    );
    assert_eq!(put(&me.id, json!({"is_public": true})).await.general(), Some("Unleash your vibe, share your profile!"));

    let pic = |id: &str| {
        let t = &t;
        let path = format!("{P}/qrcode-get/{id}/");
        async move { t.get(&path, None).await }
    };
    let found = pic(&other.id).await;
    assert_eq!(
        found.ok(),
        &json!({"profile_pic": format!("http://media.test/muback-media/user/profile/{}.png", other.id)})
    );
    assert_eq!(pic(&me.id).await.ok(), &json!({"profile_pic": null}), "no picture stored");
    pic(&private.id).await.assert_bad("Private Profile");
    let unknown = pic("nobody").await;
    assert_eq!(
        (unknown.status, unknown.response()),
        (StatusCode::BAD_REQUEST, &json!("The given UUID seems to be invalid"))
    );
}

#[tokio::test]
async fn rank_and_permute_cards_show_public_profiles_only() {
    let Some(t) = TestApp::start().await else { return };
    t.boards_ready().await;
    let pool = &t.pool;
    let user = pick(pool, &format!("{ON_BOARD} AND {PUBLIC}"), 7).await;
    let card = t.get(&format!("{P}/rank/{}/", user.muid), None).await;
    let c = card.ok();
    let keys: Vec<&str> = c.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["full_name", "role", "rank", "karma", "interest_groups"]);
    let profile = t.get(&format!("{P}/user-profile/{}/", user.muid), None).await;
    assert_eq!(c["rank"], profile.ok()["rank"], "the same rank as the profile");
    let (name, karma): (String, Option<i64>) =
        sqlx::query_as("SELECT u.full_name, CAST(w.karma AS SIGNED) FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id WHERE u.id = ?")
            .bind(&user.id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!((&c["full_name"], &c["karma"]), (&json!(name), &json!(karma.unwrap_or(0))));
    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND l.verified = 1
         GROUP BY r.title ORDER BY MIN(l.created_at), MIN(l.id)",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(c["role"], json!(roles));
    let igs: Vec<String> = sqlx::query_scalar(
        "SELECT ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
         WHERE l.user_id = ? AND l.is_active = 1 AND l.assignment_type = 'LEARNER' ORDER BY l.created_at, l.id",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(c["interest_groups"], json!(igs));

    let permute = t.get(&format!("{P}/permute/{}/", user.muid), None).await;
    let college: Option<String> = sqlx::query_scalar(
        "SELECT o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type = 'College' ORDER BY l.created_at, l.id LIMIT 1",
    )
    .bind(&user.id)
    .fetch_optional(pool)
    .await
    .unwrap();
    let (domains, _) = users::info::domains_and_goals(pool, &user.id).await.unwrap();
    assert_eq!(permute.ok(), &json!({"full_name": name, "user_domains": domains, "college_name": college}));

    let private = pick(pool, PRIVATE, 3).await;
    for card in ["rank", "permute"] {
        t.get(&format!("{P}/{card}/{}/", private.muid), None).await.assert_bad("Private Profile");
    }
    t.get(&format!("{P}/rank/nobody@mulearn/"), None).await.assert_bad("Invalid muid");
    t.get(&format!("{P}/permute/nobody@mulearn/"), None).await.assert_bad("No user data available");
}

/// Public students on the board with no wallet, ASCII muids.
const WALLETLESS: &str = "NOT EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id) AND u.muid REGEXP '^[ -~]+$'";

#[tokio::test]
async fn the_rank_card_has_no_rank_without_a_wallet() {
    let Some(t) = TestApp::start().await else { return };
    t.boards_ready().await;
    let user = pick(&t.pool, &format!("{ON_BOARD} AND {PUBLIC} AND {WALLETLESS}"), 2).await;
    let card = t.get(&format!("{P}/rank/{}/", user.muid), None).await;
    assert_eq!((&card.ok()["rank"], &card.ok()["karma"]), (&Value::Null, &json!(0)), "ADR 0013: no wallet, no rank");
    let profile = t.get(&format!("{P}/user-profile/{}/", user.muid), None).await;
    assert!(profile.ok()["rank"].is_u64(), "the board still places them, so the card's null is its own rule");
}

#[tokio::test]
async fn terms_and_preferences_are_the_callers_own() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let user = pick(pool, PUBLIC, 612).await;
    let tok = token(&user);
    let path = format!("{P}/userterm-approved/{}/", user.muid);
    let was: Option<bool> =
        sqlx::query_scalar("SELECT is_userterms_approved FROM user_settings WHERE user_id = ? ORDER BY id LIMIT 1")
            .bind(&user.id)
            .fetch_one(pool)
            .await
            .unwrap();
    let id = user.id.as_str();
    let set = |v: bool| async move {
        sqlx::query("UPDATE user_settings SET is_userterms_approved = ? WHERE user_id = ?")
            .bind(v)
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    };
    set(false).await;
    assert_eq!(t.get(&path, Some(&tok)).await.ok(), &json!({"message": "User terms are not approved."}));
    let approved = t.json("POST", &path, Some(&tok), &json!({})).await;
    assert_eq!(approved.ok(), &json!({"message": "User terms have been successfully approved."}));
    assert_eq!(t.get(&path, Some(&tok)).await.ok(), &json!({"message": "User terms are approved."}));
    let other = pick(pool, PUBLIC, 613).await;
    let theirs = t.json("POST", &format!("{P}/userterm-approved/{}/", other.muid), Some(&tok), &json!({})).await;
    assert_eq!(
        (theirs.status, theirs.general()),
        (StatusCode::FORBIDDEN, Some("You can only manage your own user terms."))
    );
    assert_eq!(t.get(&path, None).await.status, StatusCode::FORBIDDEN);
    set(was.unwrap_or(false)).await;

    let bare = pick(pool, NO_SETTINGS, 0).await;
    let none = t.get(&format!("{P}/userterm-approved/{}/", bare.muid), Some(&token(&bare))).await;
    assert_eq!((none.status, none.response()), (StatusCode::BAD_REQUEST, &json!("The user settings don't exist")));

    let prefs = t.get(&format!("{P}/user-preferences/"), Some(&tok)).await;
    let orgs: Vec<(String, String)> = sqlx::query_as(
        "SELECT o.id, o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type IN ('College', 'Company', 'School') ORDER BY l.created_at, l.id",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap();
    let orgs: Vec<Value> = orgs.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    let (domains, endgoals) = users::info::domains_and_goals(pool, &user.id).await.unwrap();
    assert_eq!(prefs.ok(), &json!({"domains": domains, "endgoals": endgoals, "orgs": orgs}));
    assert_eq!(
        t.json("PATCH", &format!("{P}/user-preferences/"), Some(&tok), &json!({})).await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(t.get(&format!("{P}/user-preferences/"), None).await.status, StatusCode::FORBIDDEN);
}
