//! The public link reads `kkem/user/status/{enc}/` and `kkem/user/{enc}/`,
//! and the shared login limit of `kkem/login/`.

use std::time::Instant;

use integrations::Limits;
use integrations::kkem::client::{NO_ANSWER, UNKNOWN};
use integrations::kkem::link::INVALID;
use serde_json::json;

use super::{PARTNER_KEY, app, fake, jsid, link};
use crate::common::assert_burst;

#[tokio::test]
async fn status_reads_the_mu_id_of_a_link() {
    let Some(t) = app(None).await else { return };
    let with = link(&jsid("7"), Some("D"), Some("someone@mulearn"));
    let res = t.get(&format!("integrations/kkem/user/status/{with}/"), None).await;
    assert_eq!(res.ok(), &json!({"muid": "someone@mulearn"}));
    let without = link(&jsid("7"), None, None);
    assert_eq!(t.get(&format!("integrations/kkem/user/status/{without}/"), None).await.ok(), &json!({"muid": null}));
    for bad in [
        "junk".to_owned(),
        super::seal("mu_id=a@mulearn"),
        super::seal("jsid=1&mu_id=a&mu_id=b"),
        super::seal("jsid=+1"),
    ] {
        t.get(&format!("integrations/kkem/user/status/{bad}/"), None).await.assert_bad(INVALID);
    }
}

#[tokio::test]
async fn details_proxy_kkems_profile_with_a_serde_body() {
    let Some(t) = app(None).await else { return };
    let j = jsid("7");
    let res = t.get(&format!("integrations/kkem/user/{}/", link(&j, None, None)), None).await;
    let n: i64 = j.parse().unwrap();
    assert_eq!(res.ok(), &json!({"job_seeker_id": n, "name": "Test Seeker"}));
    let calls = fake::kkem().calls_for(&j);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].path.as_str(), calls[0].body.clone()),
        ("/MuLearn/api/jobseeker-details", format!(r#"{{"job_seeker_id": {n}}}"#))
    );
    assert_eq!(calls[0].auth.as_deref(), Some(format!("Bearer {PARTNER_KEY}").as_str()));
    let refused = t.get(&format!("integrations/kkem/user/{}/", link(&jsid("94"), None, None)), None).await;
    refused.assert_bad("No such jobseeker");
    let empty = t.get(&format!("integrations/kkem/user/{}/", link(&jsid("95"), None, None)), None).await;
    empty.assert_bad(NO_ANSWER);
    assert_ne!(UNKNOWN, NO_ANSWER);
    t.get("integrations/kkem/user/junk/", None).await.assert_bad(INVALID);
}

#[tokio::test]
async fn the_link_reads_share_a_per_client_limit() {
    let Some(t) = app(None).await else { return };
    let rate = Limits::LINKS;
    let started = Instant::now();
    let mut served = 0;
    loop {
        let path = if served % 2 == 0 { "integrations/kkem/user/status/junk/" } else { "integrations/kkem/user/junk/" };
        let res = t.get(path, None).await;
        if res.status == 429 {
            break;
        }
        res.assert_bad(INVALID);
        served += 1;
        assert!(served <= rate.limit * 2, "never limited");
    }
    assert_burst(rate, served, started.elapsed());
}

#[tokio::test]
async fn kkem_login_shares_the_identity_login_limit() {
    let Some(t) = app(None).await else { return };
    let rate = identity::LOGIN_RATE;
    let started = Instant::now();
    let mut served = 0;
    loop {
        let res = if served % 2 == 0 {
            t.json("POST", "integrations/kkem/login/", None, &json!({})).await
        } else {
            t.json("POST", "auth/user-authentication/", None, &json!({})).await
        };
        if res.status == 429 {
            break;
        }
        assert_eq!(res.status, 400, "{}", res.json);
        served += 1;
        assert!(served <= rate.limit * 2, "never limited");
    }
    assert_burst(rate, served, started.elapsed());
}
