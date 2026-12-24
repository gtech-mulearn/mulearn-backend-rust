//! `register/email-code/` and `register/email-code/verify/`: a code for an
//! address that has no account yet, traded for the signup token.

use email_verification::codes::{MAX_ATTEMPTS, MAX_SENDS_PER_HOUR, RESEND_AFTER, TTL};
use email_verification::errors::Code;
use email_verification::{CHECKS_PER_IP, SENDS_PER_IP, address, token};
use serde_json::{Value, json};

use super::{delete, exists, fresh_email, mailed_code, refused, wrong};
use crate::common::{Pending, TestApp};

const SEND: &str = "register/email-code/";
const VERIFY: &str = "register/email-code/verify/";

fn cooldown(email: &str) -> String {
    format!("mulearn-rs:emailcode:cooldown:signup:{email}")
}

fn hour(email: &str) -> String {
    format!("mulearn-rs:emailcode:hour:{email}:{}", chrono::Utc::now().timestamp() / 3600)
}

async fn send(t: &TestApp, email: &Value) -> crate::common::Res {
    t.json("POST", SEND, None, &json!({"email": email})).await
}

async fn verify(t: &TestApp, email: &str, code: &str) -> crate::common::Res {
    t.json("POST", VERIFY, None, &json!({"email": email, "code": code})).await
}

#[tokio::test]
async fn a_signup_code_buys_a_token_for_its_address_only() {
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let email = fresh_email("signup");
    let typed = format!("  {} ", email.to_uppercase());
    let sent = send(&t, &json!(typed)).await;
    assert_eq!(sent.ok(), &json!({"expires_in": TTL, "resend_after": RESEND_AFTER, "sent_to": address::mask(&email)}));
    let code = mailed_code(&email, "signup").await;

    let again = send(&t, &json!(email)).await;
    refused(&again, Code::CodeCooldown);
    let wait = again.response()["retry_after"].as_u64().unwrap();
    assert!((1..=RESEND_AFTER).contains(&wait), "{wait}");

    let res = verify(&t, &email, wrong(&code)).await;
    refused(&res, Code::InvalidCode);
    assert_eq!(res.response(), &json!({"attempts_left": MAX_ATTEMPTS - 1}));
    refused(&verify(&t, &fresh_email("other"), &code).await, Code::CodeExpired);

    let spaced = format!("{} {}", &code[..3], &code[3..]);
    let res = verify(&t, &typed, &spaced).await;
    let got = res.ok().clone();
    assert_eq!(got["expires_in"], token::TTL);
    let now = chrono::Utc::now().timestamp();
    let key = &core.settings.secret_key;
    assert!(token::proves(key, Some(&got["email_verification_token"]), &email, now));
    assert!(!token::proves(key, Some(&got["email_verification_token"]), &fresh_email("other"), now));
    refused(&verify(&t, &email, &code).await, Code::CodeExpired);
    delete(&[cooldown(&email), hour(&email)]).await;
}

#[tokio::test]
async fn the_fifth_wrong_guess_kills_the_code() {
    let Some(t) = TestApp::start().await else { return };
    let email = fresh_email("guesses");
    send(&t, &json!(email)).await.ok();
    let code = mailed_code(&email, "signup").await;
    for left in (0..MAX_ATTEMPTS).rev() {
        let res = verify(&t, &email, wrong(&code)).await;
        refused(&res, Code::InvalidCode);
        assert_eq!(res.response()["attempts_left"], left);
    }
    refused(&verify(&t, &email, &code).await, Code::CodeExpired);
    assert!(!exists(&format!("mulearn-rs:emailcode:code:signup:{email}")).await);
    delete(&[cooldown(&email), hour(&email)]).await;
}

fn attempts(email: &str) -> String {
    format!("mulearn-rs:emailcode:attempts:signup:{email}")
}

#[tokio::test]
async fn a_new_code_gets_fresh_guesses() {
    let Some(t) = TestApp::start().await else { return };
    let email = fresh_email("fresh-guesses");
    send(&t, &json!(email)).await.ok();
    let first = mailed_code(&email, "signup").await;
    for left in [MAX_ATTEMPTS - 1, MAX_ATTEMPTS - 2] {
        assert_eq!(verify(&t, &email, wrong(&first)).await.response()["attempts_left"], left);
    }
    delete(&[cooldown(&email)]).await;
    send(&t, &json!(email)).await.ok();
    let second = mailed_code(&email, "signup").await;
    assert_eq!(verify(&t, &email, wrong(&second)).await.response()["attempts_left"], MAX_ATTEMPTS - 1);
    delete(&[cooldown(&email), hour(&email), attempts(&email)]).await;
}

#[tokio::test]
async fn guesses_past_the_last_lose_even_when_right() {
    let Some(t) = TestApp::start().await else { return };
    let email = fresh_email("past-last");
    send(&t, &json!(email)).await.ok();
    let code = mailed_code(&email, "signup").await;
    // Five guesses charged whose answers have not dropped the code yet.
    let _: () = redis::cmd("SET")
        .arg(attempts(&email))
        .arg(MAX_ATTEMPTS)
        .arg("EX")
        .arg(TTL)
        .query_async(&mut super::redis().await)
        .await
        .unwrap();
    let res = verify(&t, &email, &code).await;
    refused(&res, Code::InvalidCode);
    assert_eq!(res.response()["attempts_left"], 0);
    assert!(!exists(&format!("mulearn-rs:emailcode:code:signup:{email}")).await, "the sixth guess drops it");
    delete(&[cooldown(&email), hour(&email), attempts(&email)]).await;
}

#[tokio::test]
async fn of_racing_right_guesses_one_wins() {
    let Some(t) = TestApp::start().await else { return };
    let email = fresh_email("race");
    send(&t, &json!(email)).await.ok();
    let code = mailed_code(&email, "signup").await;
    let guesses = (0..MAX_ATTEMPTS).map(|_| verify(&t, &email, &code));
    let answers = futures_util::future::join_all(guesses).await;
    let won = answers.iter().filter(|r| r.status == 200).count();
    assert_eq!(won, 1, "{:?}", answers.iter().map(|r| &r.json).collect::<Vec<_>>());
    for lost in answers.iter().filter(|r| r.status != 200) {
        refused(lost, Code::CodeExpired);
    }
    delete(&[cooldown(&email), hour(&email)]).await;
}

#[tokio::test]
async fn only_a_free_valid_address_gets_a_code() {
    let Some(t) = TestApp::start().await else { return };
    let taken: String = sqlx::query_scalar("SELECT email FROM `user` WHERE email LIKE '%@%' ORDER BY id LIMIT 1")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    for bad in [json!(""), json!("nope"), json!("a@b"), json!(5), json!(null), json!(["a@b.org"])] {
        refused(&send(&t, &bad).await, Code::InvalidEmail);
    }
    refused(&t.json("POST", SEND, None, &json!({})).await, Code::InvalidEmail);
    for same in [taken.clone(), format!(" {} ", taken.to_uppercase())] {
        refused(&send(&t, &json!(same)).await, Code::EmailTaken);
    }
    let list = t.json("POST", SEND, None, &json!([{"email": "a@b.org"}])).await;
    assert_eq!(list.status.as_u16(), 400, "{}", list.json);
    assert_eq!(list.general(), None, "DRF's shape error, not a code: {}", list.json);
    refused(&verify(&t, "", "123456").await, Code::CodeExpired);
}

#[tokio::test]
async fn an_address_gets_five_codes_an_hour() {
    let Some(t) = TestApp::start().await else { return };
    let email = fresh_email("hourly");
    for _ in 0..MAX_SENDS_PER_HOUR {
        send(&t, &json!(email)).await.ok();
        delete(&[cooldown(&email)]).await;
    }
    let res = send(&t, &json!(email)).await;
    refused(&res, Code::CodeRateLimited);
    let wait = res.response()["retry_after"].as_u64().unwrap();
    assert!((1..=3600).contains(&wait), "{wait}");
    delete(&[cooldown(&email), hour(&email)]).await;
}

#[tokio::test]
async fn each_client_has_its_own_ceilings() {
    let Some(t) = TestApp::start().await else { return };
    for _ in 0..SENDS_PER_IP.limit {
        refused(&send(&t, &json!("nope")).await, Code::InvalidEmail);
    }
    let res = send(&t, &json!("nope")).await;
    refused(&res, Code::CodeRateLimited);
    assert!(res.response()["retry_after"].as_u64().unwrap() > 0);
    for _ in 0..CHECKS_PER_IP.limit {
        refused(&verify(&t, "nobody@example.com", "123456").await, Code::CodeExpired);
    }
    refused(&verify(&t, "nobody@example.com", "123456").await, Code::CodeRateLimited);
}

#[tokio::test]
async fn no_queue_or_no_redis_sends_nothing_and_charges_nothing() {
    let Some(p) = Pending::new(&[("MULEARN_RS_CELERY_BROKER", "redis://127.0.0.1:9/4")]).await else { return };
    let t = p.start().await;
    let email = fresh_email("noqueue");
    refused(&send(&t, &json!(email)).await, Code::MailSendFailed);
    for key in [cooldown(&email), format!("mulearn-rs:emailcode:code:signup:{email}")] {
        assert!(!exists(&key).await, "{key} given back");
    }
    let count: Option<i64> = redis::cmd("GET").arg(hour(&email)).query_async(&mut super::redis().await).await.unwrap();
    assert_eq!(count.unwrap_or(0), 0, "the hour's count given back");

    let Some(p) = Pending::new(&[("MULEARN_RS_DJANGO_CACHE_REDIS", "redis://127.0.0.1:9/1")]).await else { return };
    let t = p.start().await;
    refused(&send(&t, &json!(email)).await, Code::MailSendFailed);
    refused(&verify(&t, &email, "123456").await, Code::Unavailable);
}
