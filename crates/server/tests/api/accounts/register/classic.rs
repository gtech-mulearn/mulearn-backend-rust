//! A signup with a password and a signup token.

use accounts::register::create::stem;
use accounts::register::{PASSWORD_REQUIRED, RATE};
use email_verification::errors::Code;
use serde_json::json;

use super::{PATH, account, fields, forget, name, orphans_since, proof, role_id, rows};
use crate::common::{Pending, TestApp, wait_for_mail};
use crate::email_verification::{fresh_email, refused};

#[tokio::test]
async fn a_proven_signup_creates_the_account_and_signs_it_in() {
    let _adding = crate::common::adding_accounts().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let (email, full_name) = (fresh_email("reg"), name("classic"));
    let body = json!({
        "user": {"full_name": format!(" {full_name} "), "email": format!(" {} ", email.to_uppercase()),
                 "password": " pass word ", "role": role_id(&t.pool, "Student").await, "gender": "Male", "dob": "2001-02-03"},
        "email_verification_token": proof(&core, &email),
        "referral": "", "tempToken": "",
    });
    let got = t.json("POST", PATH, None, &body).await.ok().clone();
    let (id, muid) = account(&t.pool, &email).await.expect("created with the normalised address");
    assert_eq!(muid, format!("{}@mulearn", stem(&full_name)));
    assert_eq!(got["accessToken"], format!("access-{muid}"));
    assert_eq!(got["forwarded"], json!({"emailOrMuid": muid, "password": " pass word "}), "the password as typed");
    assert_eq!(got["data"], json!({"id": id, "muid": muid, "email": email, "role": null, "full_name": full_name}));
    assert_eq!(
        rows(&t.pool, &id).await,
        json!({"via": "signup", "proven": true, "gender": "Male", "dob": "2001-02-03", "no_password": false,
               "wallets": 1, "socials": 1, "settings": "learner/-/0", "level": "1/100", "roles": "Student/1",
               "groups": null, "referral": null})
    );
    let hash: String =
        sqlx::query_scalar("SELECT password FROM `user` WHERE id = ?").bind(&id).fetch_one(&t.pool).await.unwrap();
    assert!(platform::password::check(" pass word ", &hash));
    assert_eq!(wait_for_mail("user_registration.html", &email).await, got["data"]);

    let (twin_email, twin) = (fresh_email("twin"), json!({"full_name": full_name, "password": "another-pass"}));
    let mut body = json!({"user": twin, "email_verification_token": proof(&core, &twin_email)});
    body["user"]["email"] = json!(twin_email);
    let res = t.json("POST", PATH, None, &body).await;
    assert_eq!(res.ok()["data"]["muid"], format!("{}-1@mulearn", stem(&full_name)), "the next free muid");
    assert_eq!(res.ok()["data"]["role"], json!(null), "Mulearner by default");
    let (twin_id, _) = account(&t.pool, &twin_email).await.unwrap();
    assert_eq!(rows(&t.pool, &twin_id).await["roles"], "Mulearner/1");

    // A muid the collation folds onto the first candidate: the insert
    // clashes, and the next free one is tried (W2-REG-4).
    let folded = format!("r\u{15b}{}", &muid[2..]);
    sqlx::query("UPDATE `user` SET muid = ? WHERE id = ?").bind(&folded).bind(&id).execute(&t.pool).await.unwrap();
    let third = fresh_email("third");
    body["user"]["email"] = json!(third);
    body["email_verification_token"] = json!(proof(&core, &third));
    let res = t.json("POST", PATH, None, &body).await;
    assert_eq!(res.ok()["data"]["muid"], format!("{}-2@mulearn", stem(&full_name)));
    for e in [&third, &twin_email, &email] {
        forget(&t.pool, e).await;
    }
}

#[tokio::test]
async fn nothing_is_checked_or_written_before_the_address_is_proven() {
    let _adding = crate::common::adding_accounts().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let email = fresh_email("unproven");
    let user = json!({"full_name": name("unproven"), "email": email, "password": "long-enough"});
    for token in [json!(null), json!(proof(&core, &fresh_email("other"))), json!("1.abc"), json!(5)] {
        let res = t.json("POST", PATH, None, &json!({"user": user, "email_verification_token": token})).await;
        refused(&res, Code::EmailVerificationRequired);
    }
    let junk = json!({"user": {"email": email, "password": "x"}, "organization": "y"});
    refused(&t.json("POST", PATH, None, &junk).await, Code::EmailVerificationRequired);
    refused(&t.json("POST", PATH, None, &json!({"user": "text"})).await, Code::EmailVerificationRequired);
    assert!(account(&t.pool, &email).await.is_none());
}

#[tokio::test]
async fn a_password_is_needed_and_kept_as_typed() {
    let _adding = crate::common::adding_accounts().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let email = fresh_email("pw");
    let send = |password: Option<serde_json::Value>| {
        let mut user = json!({"full_name": name("pw"), "email": email});
        if let Some(p) = password {
            user["password"] = p;
        }
        json!({"user": user, "email_verification_token": proof(&core, &email)})
    };
    t.json("POST", PATH, None, &send(None)).await.assert_bad(PASSWORD_REQUIRED);
    t.json("POST", PATH, None, &send(Some(json!(null)))).await.assert_bad(PASSWORD_REQUIRED);
    let res = t.json("POST", PATH, None, &send(Some(json!("short")))).await;
    assert_eq!(
        fields(&res),
        json!({"user": {"password": ["Ensure this field has at least 8 characters."]}}),
        "ADR 0014, not Django's anything-goes"
    );
    let res = t.json("POST", PATH, None, &send(Some(json!("         ")))).await;
    assert_eq!(fields(&res), json!({"user": {"password": ["This field may not be blank."]}}));
    assert!(account(&t.pool, &email).await.is_none());
}

#[tokio::test]
async fn an_account_the_authserver_will_not_sign_in_is_removed() {
    let _adding = crate::common::adding_accounts().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    t.upstream.refuse_tokens();
    let email = fresh_email("refused");
    let body = json!({"user": {"full_name": name("refused"), "email": email, "password": "long-enough"},
                      "email_verification_token": proof(&core, &email)});
    let since = chrono::Utc::now().naive_utc() - chrono::Duration::seconds(1);
    t.json("POST", PATH, None, &body).await.assert_bad("Token service down");
    assert!(account(&t.pool, &email).await.is_none(), "the user row is gone");
    for table in ["wallet", "socials", "user_settings", "user_lvl_link", "user_role_link"] {
        assert_eq!(orphans_since(&t.pool, table, since).await, 0, "nothing in {table} names it");
    }
}

#[tokio::test]
async fn a_client_gets_ten_signups_an_hour() {
    let _adding = crate::common::adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    for _ in 0..RATE.limit {
        refused(&t.json("POST", PATH, None, &json!({})).await, Code::EmailVerificationRequired);
    }
    assert_eq!(t.json("POST", PATH, None, &json!({})).await.status, 429);
}
