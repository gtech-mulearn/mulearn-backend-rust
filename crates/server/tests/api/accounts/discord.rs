//! Linking a Discord account: the signed state from `connect-discord/start/`
//! and the code exchange of `connect-discord/`.

use accounts::discord::{
    AUTHORIZE, BAD_STATE, NO_CODE, NO_TOKEN, QUEUED, RATE, SCOPES, STATE_TTL, TASK, UNAVAILABLE, redirect_uri, state,
};
use axum::http::StatusCode;
use serde_json::json;
use std::collections::HashMap;

use super::R;
use crate::common::{DISCORD_CLIENT, Pending, Res, admin, someone, token, wait_for_task};

fn connect(code: &str, state: &str) -> String {
    let q =
        form_urlencoded::Serializer::new(String::new()).append_pair("code", code).append_pair("state", state).finish();
    format!("{R}/connect-discord/?{q}")
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn unavailable(res: &Res, status: StatusCode) {
    assert_eq!((res.status, res.general()), (status, Some(UNAVAILABLE)), "{}", res.json);
}

#[tokio::test]
async fn a_code_links_only_with_the_callers_own_state() {
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let (user, other) = (someone(&t.pool).await, admin(&t.pool).await);
    let tok = token(&user);
    for path in [format!("{R}/connect-discord/start/"), connect("good", "x")] {
        let res = t.get(&path, None).await;
        assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)), "{path}");
    }

    let url = t.get(&format!("{R}/connect-discord/start/"), Some(&tok)).await.ok()["url"].as_str().unwrap().to_owned();
    let (page, query) = url.split_once('?').unwrap();
    assert_eq!(page, AUTHORIZE);
    let q: HashMap<String, String> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let redirect = redirect_uri(&core);
    assert_eq!(
        (q["client_id"].as_str(), q["redirect_uri"].as_str(), q["response_type"].as_str(), q["scope"].as_str()),
        (DISCORD_CLIENT, redirect.as_str(), "code", "identify guilds.join")
    );
    assert_eq!(SCOPES, "identify guilds.join");
    let mine = &q["state"];

    for path in [format!("{R}/connect-discord/"), connect("", mine)] {
        t.get(&path, Some(&tok)).await.assert_bad(NO_CODE);
    }
    let foreign = state(&core, &other.id, now());
    let expired = state(&core, &user.id, now() - STATE_TTL - 1);
    for bad in ["", "junk", foreign.as_str(), expired.as_str()] {
        t.get(&connect("good", bad), Some(&tok)).await.assert_bad(BAD_STATE);
    }

    // A fresh code each run: the queue keeps earlier runs' tasks.
    let good = format!("good-{}", uuid::Uuid::new_v4().simple());
    assert_eq!(t.get(&connect(&good, mine), Some(&tok)).await.general(), Some(QUEUED));
    let exchanged = format!("{DISCORD_CLIENT}|test-discord-secret|authorization_code|{redirect}|{good}");
    wait_for_task(TASK, &json!([exchanged, user.id])).await;
    for refused in ["refused", "html", "tokenless", "empty"] {
        t.get(&connect(refused, mine), Some(&tok)).await.assert_bad(NO_TOKEN);
    }
    // Five codes went to Discord; refused states did not count.
    for _ in 5..RATE.limit {
        t.get(&connect("refused", mine), Some(&tok)).await.assert_bad(NO_TOKEN);
    }
    assert_eq!(t.get(&connect("good", mine), Some(&tok)).await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn discord_or_the_queue_being_away_is_unavailable() {
    for (overrides, status) in [
        (vec![("MULEARN_RS_DISCORD_API", "http://127.0.0.1:9")], StatusCode::BAD_REQUEST),
        (vec![("DISCORD_CLIENT_SECRET", "")], StatusCode::SERVICE_UNAVAILABLE),
        (vec![("MULEARN_RS_CELERY_BROKER", "redis://127.0.0.1:9/0")], StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let Some(p) = Pending::new(&overrides).await else { return };
        let core = p.core().await;
        let t = p.start().await;
        let user = someone(&t.pool).await;
        let res = t.get(&connect("good", &state(&core, &user.id, now())), Some(&token(&user))).await;
        unavailable(&res, status);
        if core.settings.discord_app.is_none() {
            unavailable(&t.get(&format!("{R}/connect-discord/start/"), Some(&token(&user))).await, status);
        }
    }
}

#[tokio::test]
async fn the_test_app_never_reaches_the_real_discord() {
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    assert!(core.settings.discord_api.starts_with("http://127.0.0.1:"), "{}", core.settings.discord_api);
    assert_eq!(core.settings.discord_app.as_ref().map(|a| a.client_id.as_str()), Some(DISCORD_CLIENT));
}
