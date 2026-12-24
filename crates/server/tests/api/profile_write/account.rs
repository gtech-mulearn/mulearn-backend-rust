//! Account edit (valid and DRF's errors per field), change-password and
//! profile sharing.

use serde_json::{Value, json};

use super::{P, mentions};
use crate::common::{PUBLIC, TestApp, pick, token};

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

    let bad = t.json("PATCH", &format!("{P}/"), Some(&tok), &json!({"gender": "Robot", "dob": "31-12-2001"})).await;
    assert_eq!(bad.status, 400, "{}", bad.json);
    assert!(mentions(&bad, r#"\"Robot\" is not a valid choice."#), "{}", bad.json);
    assert!(bad.response()["dob"].is_array());

    // Another inbox, valid or not, taken or not, goes through the verified
    // change flow; the refusal comes before any field is looked at.
    for email in [json!("nope"), json!(other_email), json!(5)] {
        let moved = t.json("PATCH", &format!("{P}/"), Some(&tok), &json!({"email": email, "gender": "Robot"})).await;
        assert_eq!(moved.status, 400, "{}", moved.json);
        assert_eq!(moved.json["message"]["error_code"], "email_change_requires_verification", "{}", moved.json);
        assert_eq!(moved.general(), Some("To change your email, use Account settings → Change email."));
    }
    let own: String =
        sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(&user.id).fetch_one(&t.pool).await.unwrap();
    let same =
        t.json("PATCH", &format!("{P}/"), Some(&tok), &json!({"email": format!("  {}  ", own.to_uppercase())})).await;
    assert_eq!(same.ok()["email"], own.to_uppercase(), "the same inbox in other letters is saved as sent, trimmed");
    let restore = t.json("PATCH", &format!("{P}/"), Some(&tok), &json!({"email": own})).await;
    assert_eq!(restore.ok()["email"], own);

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
