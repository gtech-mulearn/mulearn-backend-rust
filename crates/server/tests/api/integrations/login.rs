//! `kkem/login/`: the password proxy, and the link it makes with `param`.

use integrations::kkem::client::{BAD_JSID, NO_ANSWER, UNREACHABLE};
use integrations::kkem::link::INVALID;
use integrations::kkem::login::{DOWN, LINKED, LOGGED_IN, NO_MATCH};
use integrations::kkem::store::{ALREADY, NO_ACCOUNT, TAKEN};
use serde_json::json;

use super::{PARTNER_KEY, app, dwms_id, email, fake, jsid, link, links_of};
use crate::common::{adding_accounts, drop_account, throwaway, wait_for_mail};

const PATH: &str = "integrations/kkem/login/";

#[tokio::test]
async fn a_login_answers_only_the_two_tokens() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let u = throwaway(&t.pool, "kkem-login").await;
    let res = t.json("POST", PATH, None, &json!({"emailOrMuid": u.muid, "password": "pw", "extra": 1})).await;
    assert_eq!(res.general(), Some(LOGGED_IN));
    let tokens = json!({"accessToken": format!("access-{}", u.muid), "refreshToken": format!("refresh-{}", u.muid)});
    assert_eq!(res.ok(), &tokens, "nothing else of the authserver's answer");
    let form = t.form("POST", PATH, None, &format!("emailOrMuid={}&password=pw", u.muid.replace('@', "%40"))).await;
    assert_eq!(form.ok(), &tokens, "form bodies work too");
    // The fake authserver refuses anything but a μID, and is down for "html@".
    t.json("POST", PATH, None, &json!({"emailOrMuid": "nobody@example.com", "password": "pw"}))
        .await
        .assert_bad(NO_MATCH);
    t.json("POST", PATH, None, &json!({"emailOrMuid": "html@mulearn.test", "password": "pw"})).await.assert_bad(DOWN);
    for body in [
        json!({}),
        json!({"emailOrMuid": u.muid}),
        json!({"password": "pw"}),
        json!({"emailOrMuid": "", "password": "pw"}),
    ] {
        t.json("POST", PATH, None, &body).await.assert_bad(NO_MATCH);
    }
    drop_account(&t.pool, &u).await;
}

#[tokio::test]
async fn a_login_with_param_links_the_account_and_tells_kkem() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let u = throwaway(&t.pool, "kkem-link").await;
    let mail = email(&t.pool, &u).await;
    let j = jsid("7");
    let param = link(&j, Some("DW-1"), None);
    let body = json!({"emailOrMuid": u.muid, "password": "pw", "param": param});
    let res = t.json("POST", PATH, None, &body).await;
    assert_eq!(res.general(), Some(LINKED));
    let rows = links_of(&t.pool, &u).await;
    assert_eq!(rows.len(), 1);
    let (link_id, value, verified, dwms) = rows[0].clone();
    assert_eq!((value.as_str(), verified, dwms.as_deref()), (j.as_str(), true, Some("DW-1")));
    assert_eq!(res.ok()["accessToken"], format!("access-{}", u.muid));
    let data = json!({"email": mail, "full_name": "Throwaway", "muid": u.muid, "link_id": link_id, "verified": true});
    assert_eq!(res.ok()["data"], data);
    let calls = fake::kkem().calls_for(&j);
    assert_eq!(calls.len(), 1, "KKEM is told once");
    assert_eq!(calls[0].path, "/MuLearn/api/update/muLearnId");
    assert_eq!(calls[0].body, format!(r#"{{"mu_id": "{}", "jsid": {j}, "email_id": "{mail}"}}"#, u.muid));
    assert_eq!(calls[0].auth.as_deref(), Some(format!("Bearer {PARTNER_KEY}").as_str()));
    assert!(!calls[0].typed, "no Content-Type, as Django sent it");
    let context = wait_for_mail("integration_successful.html", &mail).await;
    assert_eq!(context, json!({"email": mail, "full_name": "Throwaway", "muid": u.muid}));

    // The same link again: the existing link, KKEM not told again.
    let again = t.json("POST", PATH, None, &body).await;
    assert_eq!(again.ok()["data"]["link_id"], link_id);
    assert_eq!(fake::kkem().calls_for(&j).len(), 1);
    // Another jsid while linked.
    let other = json!({"emailOrMuid": u.muid, "password": "pw", "param": link(&jsid("7"), Some("DW-2"), None)});
    t.json("POST", PATH, None, &other).await.assert_bad(ALREADY);
    assert_eq!(links_of(&t.pool, &u).await.len(), 1);
    drop_account(&t.pool, &u).await;
}

#[tokio::test]
async fn nothing_is_linked_before_the_password_is_proved() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let u = throwaway(&t.pool, "kkem-nopw").await;
    let j = jsid("7");
    let param = link(&j, Some("DW-1"), None);
    // The fake authserver refuses the account's email: the password is not proved.
    let by_email = json!({"emailOrMuid": email(&t.pool, &u).await, "password": "pw", "param": param});
    t.json("POST", PATH, None, &by_email).await.assert_bad(NO_MATCH);
    t.json("POST", PATH, None, &json!({"emailOrMuid": u.muid, "param": param})).await.assert_bad(NO_MATCH);
    assert_eq!(links_of(&t.pool, &u).await, []);
    assert!(fake::kkem().calls_for(&j).is_empty());
    drop_account(&t.pool, &u).await;
}

#[tokio::test]
async fn a_kkem_refusal_rolls_the_link_back() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let u = throwaway(&t.pool, "kkem-refused").await;
    for (prefix, text) in [("91", BAD_JSID), ("92", UNREACHABLE), ("93", NO_ANSWER)] {
        let j = jsid(prefix);
        let body = json!({"emailOrMuid": u.muid, "password": "pw", "param": link(&j, Some("DW-9"), None)});
        t.json("POST", PATH, None, &body).await.assert_bad(text);
        assert_eq!(fake::kkem().calls_for(&j).len(), 1, "{prefix}: KKEM was asked");
        assert_eq!(links_of(&t.pool, &u).await, [], "{prefix}: no link is left behind");
    }
    drop_account(&t.pool, &u).await;
}

#[tokio::test]
async fn bad_links_and_unknown_accounts_are_refused() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let u = throwaway(&t.pool, "kkem-badlink").await;
    let j = jsid("7");
    let ask = |param: String| json!({"emailOrMuid": u.muid, "password": "pw", "param": param});
    for param in [
        "not-a-link".to_owned(),
        link(&j, None, None),
        super::seal(&format!("jsid={j}&dwms_id=D&jsid=1")),
        super::seal(&format!("jsid={j}&dwms_id=D&extra=1")),
        super::seal("jsid=12a&dwms_id=D"),
        link(&j, Some(&"d".repeat(256)), None),
    ] {
        t.json("POST", PATH, None, &ask(param.clone())).await.assert_bad(INVALID);
    }
    let blank = t.json("POST", PATH, None, &json!({"emailOrMuid": u.muid, "password": "pw", "param": [1]})).await;
    assert_eq!(blank.json["message"]["general"][0], json!({"param": ["Not a valid string."]}));
    let nobody = json!({"emailOrMuid": "rs-nobody-kkem@mulearn", "password": "pw", "param": link(&j, Some("D"), None)});
    t.json("POST", PATH, None, &nobody).await.assert_bad(NO_ACCOUNT);
    assert_eq!(links_of(&t.pool, &u).await, []);
    assert!(fake::kkem().calls_for(&j).is_empty());
    drop_account(&t.pool, &u).await;
}

#[tokio::test]
async fn a_jsid_another_account_holds_is_taken_and_a_relink_updates_dwms_id() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let (a, b) = (throwaway(&t.pool, "kkem-a").await, throwaway(&t.pool, "kkem-b").await);
    let held = jsid("7");
    let res = t
        .json(
            "POST",
            PATH,
            None,
            &json!({"emailOrMuid": a.muid, "password": "pw", "param": link(&held, Some("D-A"), None)}),
        )
        .await;
    assert_eq!(res.general(), Some(LINKED));
    // b's own unverified link (as `authorization/` writes it), then b tries a's jsid.
    let own = jsid("7");
    sqlx::query(
        "INSERT INTO integration_authorization (id, integration_id, user_id, integration_value, verified, additional_field, created_at, updated_at)
         VALUES (UUID(), ?, ?, ?, 0, 'D-1', UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(dwms_id(&t.pool).await)
    .bind(&b.id)
    .bind(&own)
    .execute(&t.pool)
    .await
    .unwrap();
    let steal = json!({"emailOrMuid": b.muid, "password": "pw", "param": link(&held, Some("D-B"), None)});
    t.json("POST", PATH, None, &steal).await.assert_bad(TAKEN);
    assert_eq!(links_of(&t.pool, &b).await[0].1, own, "b's link is untouched");
    // b links its own jsid with a new dwms_id: the row is updated and verified.
    let relink = json!({"emailOrMuid": b.muid, "password": "pw", "param": link(&own, Some("D-2"), None)});
    assert_eq!(t.json("POST", PATH, None, &relink).await.general(), Some(LINKED));
    let rows = links_of(&t.pool, &b).await;
    assert_eq!((rows.len(), rows[0].2, rows[0].3.as_deref()), (1, true, Some("D-2")));
    drop_account(&t.pool, &a).await;
    drop_account(&t.pool, &b).await;
}
