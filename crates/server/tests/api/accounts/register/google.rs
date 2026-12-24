//! A signup with a Google `tempToken`.

use accounts::register::google::{HAS_PASSWORD, SUSPENDED};
use email_verification::errors::Code;
use identity::authserver::{GOOGLE_NO_EMAIL, GOOGLE_REFUSED, UNAVAILABLE, UNEXPECTED};
use serde_json::{Value, json};

use super::{PATH, account, app, fields, forget, google_token, name, proof, role_id, rows};
use crate::common::{Pending, TestApp};
use crate::email_verification::{fresh_email, refused};

/// A signup with the raw `token` and `user`.
async fn send(t: &TestApp, token: &str, user: Value) -> crate::common::Res {
    t.json("POST", PATH, None, &json!({"tempToken": token, "user": user})).await
}

/// A Google signup for `email` with `user` beside the token.
async fn google(t: &TestApp, email: &str, full_name: Option<&str>, verified: bool, user: Value) -> crate::common::Res {
    let body = json!({"tempToken": google_token(email, full_name, verified), "user": user});
    t.json("POST", PATH, None, &body).await
}

#[tokio::test]
async fn google_gives_the_address_and_a_password_less_account() {
    let _adding = crate::common::adding_accounts().await;
    let Some((_, t)) = app().await else { return };
    let (email, full_name) = (fresh_email("google"), name("google"));
    let mentor = role_id(&t.pool, "Mentor").await;
    let spoof = fresh_email("spoof");
    let user = json!({"email": spoof, "password": "x", "role": mentor, "preferred_mentor_tier": "IG_MENTOR"});
    let res = google(&t, &format!(" {} ", email.to_uppercase()), Some(&full_name), true, user).await;
    let got = res.ok().clone();
    let (id, muid) = account(&t.pool, &email).await.expect("Google's address, normalised");
    assert!(account(&t.pool, &spoof).await.is_none(), "never the client's");
    assert_eq!(
        (&got["accessToken"], &got["refreshToken"]),
        (&json!(format!("access-{id}")), &json!(format!("refresh-{id}")))
    );
    assert_eq!(got["data"], json!({"id": id, "muid": muid, "email": email, "role": "Mentor", "full_name": full_name}));
    let r = rows(&t.pool, &id).await;
    assert_eq!(
        (&r["via"], &r["no_password"], &r["settings"], &r["roles"]),
        (&json!("google"), &json!(true), &json!("learner/IG_MENTOR/0"), &json!("Mentor/0"))
    );

    // A second try finds the account: tokens again, the stored type kept.
    let res = google(
        &t,
        &email,
        Some("Other Name"),
        true,
        json!({"full_name": "Typed", "preferred_mentor_tier": "COMPANY_MENTOR"}),
    )
    .await;
    assert_eq!(res.ok()["data"], got["data"]);
    assert_eq!(res.ok()["accessToken"], format!("access-{id}"));
    assert_eq!(rows(&t.pool, &id).await["settings"], "learner/IG_MENTOR/0", "never overwritten");

    let typed = fresh_email("typed");
    let res = google(&t, &typed, Some("Google Name"), true, json!({"full_name": " Typed Name "})).await;
    assert_eq!(res.ok()["data"]["full_name"], "Typed Name", "the form's name first");
    forget(&t.pool, &typed).await;
    forget(&t.pool, &email).await;
}

#[tokio::test]
async fn a_password_less_account_gets_its_type_and_proof_on_a_retry() {
    let _adding = crate::common::adding_accounts().await;
    let Some((_, t)) = app().await else { return };
    let email = fresh_email("orphan");
    let mentor = role_id(&t.pool, "Mentor").await;
    google(&t, &email, Some(&name("orphan")), true, json!({"role": mentor})).await.ok();
    let (id, _) = account(&t.pool, &email).await.unwrap();
    sqlx::query("UPDATE `user` SET email_verified_at = NULL, email_verified_via = NULL WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let unclaimed = google(&t, &email, None, false, json!({"preferred_mentor_tier": "COMPANY_MENTOR"})).await;
    refused(&unclaimed, Code::EmailVerificationRequired);
    let r = rows(&t.pool, &id).await;
    assert_eq!((&r["via"], &r["settings"]), (&json!(null), &json!("learner/-/0")), "no claim: no tokens, no change");
    google(&t, &email, None, true, json!({"preferred_mentor_tier": "CAMPUS_MENTOR"})).await.ok();
    assert_eq!(rows(&t.pool, &id).await["settings"], "learner/-/0", "never a type nobody may pick");
    google(&t, &email, None, true, json!({"preferred_mentor_tier": "COMPANY_MENTOR"})).await.ok();
    let r = rows(&t.pool, &id).await;
    assert_eq!((&r["via"], &r["settings"]), (&json!("google"), &json!("learner/COMPANY_MENTOR/0")));
    google(&t, &email, None, true, json!({"preferred_mentor_tier": "IG_MENTOR"})).await.ok();
    assert_eq!(rows(&t.pool, &id).await["settings"], "learner/COMPANY_MENTOR/0", "only a missing type is filled");

    let learner = fresh_email("orphan-learner");
    google(&t, &learner, Some(&name("orphan")), true, json!({})).await.ok();
    google(&t, &learner, None, true, json!({"preferred_mentor_tier": "IG_MENTOR"})).await.ok();
    let (lid, _) = account(&t.pool, &learner).await.unwrap();
    assert_eq!(rows(&t.pool, &lid).await["settings"], "learner/-/0", "only a Mentor gets a type");
    forget(&t.pool, &learner).await;
    forget(&t.pool, &email).await;
}

#[tokio::test]
async fn an_account_google_does_not_own_is_never_handed_over() {
    let _adding = crate::common::adding_accounts().await;
    let Some((core, t)) = app().await else { return };
    let with_password = fresh_email("haspw");
    let body = json!({"user": {"full_name": name("haspw"), "email": with_password, "password": "long-enough"},
                      "email_verification_token": proof(&core, &with_password)});
    t.json("POST", PATH, None, &body).await.ok();
    google(&t, &with_password.to_uppercase(), None, true, json!({})).await.assert_bad(HAS_PASSWORD);

    let held = fresh_email("held");
    google(&t, &held, Some(&name("held")), true, json!({})).await.ok();
    let (id, _) = account(&t.pool, &held).await.unwrap();
    let set = |sql: &'static str| {
        let (pool, id) = (t.pool.clone(), id.clone());
        async move { sqlx::query(sql).bind(id).execute(&pool).await.unwrap() }
    };
    set("UPDATE `user` SET suspended_at = UTC_TIMESTAMP() WHERE id = ?").await;
    google(&t, &held, None, true, json!({})).await.assert_bad(SUSPENDED);
    let suspended_by = "UPDATE `user` SET suspended_at = NULL, suspended_by = (SELECT id FROM (SELECT id FROM `user` LIMIT 1) x) WHERE id = ?";
    set(suspended_by).await;
    google(&t, &held, None, true, json!({})).await.assert_bad(SUSPENDED);
    set("UPDATE `user` SET suspended_by = NULL WHERE id = ?").await;
    set("UPDATE `user` SET suspended_at = NULL, deleted_at = UTC_TIMESTAMP() WHERE id = ?").await;
    google(&t, &held, None, true, json!({})).await.assert_bad(HAS_PASSWORD);

    // A legacy row: Django's validator refuses such an address today.
    let tag = uuid::Uuid::new_v4().simple().to_string();
    let accented = format!("jósé-{tag}@example.com");
    let plain = format!("jose-{tag}@example.com");
    google(&t, &plain, Some(&name("accent")), true, json!({})).await.ok();
    sqlx::query("UPDATE `user` SET email = ? WHERE email = ?")
        .bind(&accented)
        .bind(&plain)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = google(&t, &plain, Some(&name("plain")), true, json!({})).await;
    assert_eq!(
        fields(&res),
        json!({"user": {"email": ["user with this email already exists."]}}),
        "a look-alike is not the holder"
    );
    for email in [&with_password, &held, &accented] {
        forget(&t.pool, email).await;
    }
}

#[tokio::test]
async fn googles_refusals_reach_the_caller() {
    let _adding = crate::common::adding_accounts().await;
    let Some((_, t)) = app().await else { return };
    let email = fresh_email("grefused");
    send(&t, "expired", json!({})).await.assert_bad("Google session expired");
    send(&t, "bare-refusal", json!({})).await.assert_bad(GOOGLE_REFUSED);
    send(&t, "html", json!({})).await.assert_bad(UNEXPECTED);
    send(&t, r#"{"email": ""}"#, json!({})).await.assert_bad(GOOGLE_NO_EMAIL);
    let res = send(&t, "expired", json!("text")).await;
    assert_eq!(
        fields(&res),
        json!({"user": {"non_field_errors": ["Invalid data. Expected a dictionary, but got str."]}}),
        "checked before the token is spent"
    );
    refused(&google(&t, &email, Some("No Claim"), false, json!({})).await, Code::EmailVerificationRequired);
    t.upstream.refuse_tokens();
    google(&t, &email, Some(&name("grefused")), true, json!({})).await.assert_bad("Token service down");
    assert!(account(&t.pool, &email).await.is_none(), "neither left an account");
}

#[tokio::test]
async fn the_internal_routes_need_the_key() {
    let _adding = crate::common::adding_accounts().await;
    for (key, text) in [("", UNAVAILABLE), ("not-the-key", "Invalid protection key")] {
        let Some(p) = Pending::new(&[("PROTECTED_API_KEY", key)]).await else { return };
        let t = p.start().await;
        let email = fresh_email("key");
        google(&t, &email, Some("Key"), true, json!({})).await.assert_bad(text);
    }
}
