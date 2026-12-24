//! `email-verification/change/request/` and `change/confirm/`: moving the
//! account to an address whose inbox has answered.

use email_verification::address;
use email_verification::errors::Code;
use serde_json::{Value, json};

use super::{
    V, delete, exists, fresh_email, links, mailed_code, mailed_links, proof, refused, restore, save, set_user, wrong,
};
use crate::common::{Res, TestApp, token, wait_for_mail};
use crate::users::{bare, lock};

const PASSWORD: &str = "Old-pass-1";

fn keys(user_id: &str) -> Vec<String> {
    ["cooldown:change", "code:account", "code:change"].map(|k| format!("mulearn-rs:emailcode:{k}:{user_id}")).to_vec()
}

async fn request(t: &TestApp, tok: &str, body: Value) -> Res {
    t.json("POST", &format!("{V}/change/request/"), Some(tok), &body).await
}

async fn confirm(t: &TestApp, tok: &str, code: &str) -> Res {
    t.json("POST", &format!("{V}/change/confirm/"), Some(tok), &json!({"code": code})).await
}

#[tokio::test]
async fn an_account_moves_with_its_password_and_the_new_inboxs_code() {
    let Some(t) = TestApp::start().await else { return };
    let _guard = lock().await;
    let (user, other) = (bare(&t.pool, 30).await, bare(&t.pool, 31).await);
    let saved = save(&t.pool, &user.id).await;
    let (old, new) = (fresh_email("old"), fresh_email("new"));
    let hash = platform::password::make(PASSWORD);
    set_user(&t.pool, &user.id, &old, Some("account"), Some(&hash)).await;
    mailed_links(&t.pool, &user.id).await;
    let _: () =
        redis::cmd("SET").arg(&keys(&user.id)[1]).arg("x").query_async(&mut super::redis().await).await.unwrap();
    let tok = token(&user);

    refused(&request(&t, &tok, json!({"new_email": new})).await, Code::PasswordRequired);
    refused(&request(&t, &tok, json!({"new_email": new, "current_password": ""})).await, Code::PasswordRequired);
    refused(&request(&t, &tok, json!({"new_email": new, "current_password": "wrong"})).await, Code::InvalidPassword);
    refused(&request(&t, &tok, json!({"new_email": "nope", "current_password": PASSWORD})).await, Code::InvalidEmail);
    refused(
        &request(&t, &tok, json!({"new_email": old.to_uppercase(), "current_password": PASSWORD})).await,
        Code::EmailUnchanged,
    );
    let (others, taken) = (save(&t.pool, &other.id).await, fresh_email("taken"));
    set_user(&t.pool, &other.id, &taken, None, others.password.as_deref()).await;
    refused(
        &request(&t, &tok, json!({"new_email": taken.to_uppercase(), "current_password": PASSWORD})).await,
        Code::EmailTaken,
    );
    restore(&t.pool, &other.id, &others).await;

    let sent =
        request(&t, &tok, json!({"new_email": format!(" {} ", new.to_uppercase()), "current_password": PASSWORD}))
            .await;
    assert_eq!(sent.ok()["sent_to"], address::mask(&new));
    let code = mailed_code(&new, "change").await;
    refused(&confirm(&t, &tok, wrong(&code)).await, Code::InvalidCode);
    assert_eq!(confirm(&t, &tok, &code).await.ok(), &json!({"email": new, "verified": true}));

    assert_eq!(proof(&t.pool, &user.id).await, (new.clone(), true, Some("email_change".into())));
    assert_eq!(links(&t.pool, &user.id).await, (0, 0), "the old inbox's link and OTP are revoked");
    for key in keys(&user.id).iter().skip(1) {
        assert!(!exists(key).await, "{key} revoked");
    }
    let notice = wait_for_mail("email_changed.html", &old).await;
    assert_eq!(notice["new_email_masked"], address::mask(&new));
    assert!(notice["changed_at"].as_str().unwrap().ends_with(" IST"), "{notice}");
    refused(&confirm(&t, &tok, &code).await, Code::CodeExpired);

    restore(&t.pool, &user.id, &saved).await;
    delete(&keys(&user.id)).await;
}

#[tokio::test]
async fn a_passwordless_account_needs_none_and_a_taken_address_is_refused_at_the_end() {
    let Some(t) = TestApp::start().await else { return };
    let _guard = lock().await;
    let (user, other) = (bare(&t.pool, 30).await, bare(&t.pool, 31).await);
    let (saved, others) = (save(&t.pool, &user.id).await, save(&t.pool, &other.id).await);
    let (old, new) = (fresh_email("plain"), fresh_email("wanted"));
    set_user(&t.pool, &user.id, &old, None, None).await;
    let tok = token(&user);
    t.json("POST", &format!("{V}/change/request/"), Some(&tok), &json!({"new_email": new})).await.ok();
    let code = mailed_code(&new, "change").await;
    set_user(&t.pool, &other.id, &new, None, others.password.as_deref()).await;
    let res = t.json("POST", &format!("{V}/change/confirm/"), Some(&tok), &json!({"code": code})).await;
    refused(&res, Code::EmailTaken);
    assert_eq!(proof(&t.pool, &user.id).await, (old, false, None));

    restore(&t.pool, &other.id, &others).await;
    restore(&t.pool, &user.id, &saved).await;
    delete(&keys(&user.id)).await;
}
