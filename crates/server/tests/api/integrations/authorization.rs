//! `kkem/authorization/` (C-Q1 override): a logged-in request to link the
//! caller's own account, mailed with a link-bound token; the confirm and
//! the always-failing pairs answer 405.

use integrations::Limits;
use integrations::kkem::authorization::{NOT_YOURS, REQUESTED};
use integrations::kkem::link::INVALID;
use integrations::kkem::mail::confirmed_link;
use platform::config::Secret;
use serde_json::json;

use super::{app, email, fake, jsid, link, links_of};
use crate::common::{SECRET, adding_accounts, drop_account, throwaway, token, wait_for_mail};

const PATH: &str = "integrations/kkem/authorization/";

#[tokio::test]
async fn a_request_writes_an_unverified_link_and_mails_a_bound_token() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let u = throwaway(&t.pool, "kkem-req").await;
    let mail = email(&t.pool, &u).await;
    let tok = token(&u);
    let j = jsid("7");
    let res = t
        .json(
            "POST",
            PATH,
            Some(&tok),
            &json!({"emailOrMuid": mail, "param": link(&j, Some("DW-5"), None), "verified": true}),
        )
        .await;
    assert_eq!(res.general(), Some(REQUESTED));
    assert_eq!(res.ok(), &json!({}));
    let rows = links_of(&t.pool, &u).await;
    assert_eq!(rows.len(), 1);
    let (link_id, value, verified, dwms) = rows[0].clone();
    assert_eq!(
        (value.as_str(), verified, dwms.as_deref()),
        (j.as_str(), false, Some("DW-5")),
        "a client's verified is ignored"
    );
    assert!(fake::kkem().calls_for(&j).is_empty(), "KKEM is not told of a request");
    let context = wait_for_mail("verify_integration.html", &mail).await;
    let mailed = context["token"].as_str().unwrap().to_owned();
    assert_eq!(
        context,
        json!({"email": mail, "full_name": "Throwaway", "muid": u.muid, "link_id": link_id, "verified": false, "token": mailed})
    );
    let now = chrono::Utc::now().timestamp();
    assert_eq!(confirmed_link(&Secret::new(SECRET), &mailed, now).as_deref(), Some(link_id.as_str()));
    assert_eq!(confirmed_link(&Secret::new(SECRET), &mailed, now + 3_601), None, "it lives an hour");
    assert_eq!(mailed.matches('.').count(), 2, "never a JWT: link id, expiry and seal");
    // A second request for the same account updates the same row.
    let k = jsid("7");
    let again =
        t.json("POST", PATH, Some(&tok), &json!({"emailOrMuid": u.muid, "param": link(&k, Some("DW-6"), None)})).await;
    assert_eq!(again.general(), Some(REQUESTED));
    let rows = links_of(&t.pool, &u).await;
    assert_eq!(
        (rows.len(), rows[0].0.as_str(), rows[0].1.as_str(), rows[0].3.as_deref()),
        (1, link_id.as_str(), k.as_str(), Some("DW-6"))
    );
    drop_account(&t.pool, &u).await;
}

#[tokio::test]
async fn only_the_callers_own_account_with_a_login_and_known_fields() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let (u, other) = (throwaway(&t.pool, "kkem-own").await, throwaway(&t.pool, "kkem-other").await);
    let tok = token(&u);
    let param = link(&jsid("7"), Some("D"), None);
    let anon = t.json("POST", PATH, None, &json!({"emailOrMuid": u.muid, "param": param})).await;
    assert_eq!(anon.status, 403, "{}", anon.json);
    for someone in [other.muid.clone(), email(&t.pool, &other).await, "rs-nobody@mulearn".into()] {
        let res = t.json("POST", PATH, Some(&tok), &json!({"emailOrMuid": someone, "param": param})).await;
        assert_eq!((res.status.as_u16(), res.general()), (403, Some(NOT_YOURS)), "{someone}");
    }
    let unknown =
        t.json("POST", PATH, Some(&tok), &json!({"emailOrMuid": u.muid, "param": param, "password": "x"})).await;
    assert_eq!(unknown.json["message"]["general"][0], json!({"password": ["Unknown field."]}));
    let missing = t.json("POST", PATH, Some(&tok), &json!({"emailOrMuid": u.muid})).await;
    assert_eq!(missing.json["message"]["general"][0], json!({"param": ["This field is required."]}));
    // The limit counts every request (as DRF's throttles did): the caller has used 5, so `other` sends the rest.
    let tok = token(&other);
    let list = t.json("POST", PATH, Some(&tok), &json!([1])).await;
    assert_eq!(
        list.json["message"]["general"][0],
        json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]})
    );
    let form =
        t.form("POST", PATH, Some(&tok), &format!("emailOrMuid={}&param=nope", other.muid.replace('@', "%40"))).await;
    form.assert_bad(INVALID);
    assert!(links_of(&t.pool, &u).await.is_empty() && links_of(&t.pool, &other).await.is_empty());
    drop_account(&t.pool, &u).await;
    drop_account(&t.pool, &other).await;
}

#[tokio::test]
async fn requests_are_limited_per_user() {
    let Some(t) = app(None).await else { return };
    let _accounts = adding_accounts().await;
    let (u, v) = (throwaway(&t.pool, "kkem-lim").await, throwaway(&t.pool, "kkem-lim2").await);
    let tok = token(&u);
    for _ in 0..Limits::REQUESTS.limit {
        let res = t.json("POST", PATH, Some(&tok), &json!({"emailOrMuid": u.muid, "param": "x"})).await;
        res.assert_bad(INVALID);
    }
    let limited = t.json("POST", PATH, Some(&tok), &json!({"emailOrMuid": u.muid, "param": "x"})).await;
    assert_eq!(limited.status, 429, "{}", limited.json);
    let fresh = t.json("POST", PATH, Some(&token(&v)), &json!({"emailOrMuid": v.muid, "param": "x"})).await;
    fresh.assert_bad(INVALID);
    drop_account(&t.pool, &u).await;
    drop_account(&t.pool, &v).await;
}

#[tokio::test]
async fn the_confirm_and_the_broken_pairs_are_not_served() {
    let Some(t) = app(None).await else { return };
    for method in ["GET", "POST", "PATCH", "PUT", "DELETE"] {
        let res = t.json(method, "integrations/kkem/authorization/some-token/", None, &json!({})).await;
        assert_eq!(res.status, 405, "{method}: {}", res.json);
    }
    for method in ["GET", "PATCH", "PUT", "DELETE"] {
        let res = t.json(method, PATH, None, &json!({})).await;
        assert_eq!(res.status, 405, "{method} authorization/");
    }
}
