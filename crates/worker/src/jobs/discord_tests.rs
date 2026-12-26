use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{HeaderMap, Method as AxMethod, StatusCode as AxStatus, Uri};
use platform::config::Secret;
use serde_json::json;

use super::*;
use crate::jobs::test_ctx::{ctx, drop_user, new_user};
use crate::testing::Env;

const TOKEN: &str = "oauth-token-never-logged";

/// One request the fake saw: method, path, `Authorization`, body.
type Seen = (String, String, String, String);

/// A fake Discord API on 127.0.0.1: `/users/@me` answers `me`, the guild
/// join answers the next code of `joins` (201 once used up).
#[derive(Clone)]
struct Fake {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Fake {
    async fn start(me: (u16, Value), joins: &[u16]) -> Self {
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let joins = Arc::new(Mutex::new(joins.iter().rev().copied().collect::<Vec<u16>>()));
        let log = Arc::clone(&seen);
        let app = axum::Router::new().fallback(move |method: AxMethod, uri: Uri, headers: HeaderMap, body: Bytes| {
            let (log, joins, me) = (Arc::clone(&log), Arc::clone(&joins), me.clone());
            async move {
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
                log.lock().unwrap().push((
                    method.to_string(),
                    uri.path().to_owned(),
                    auth,
                    String::from_utf8_lossy(&body).into(),
                ));
                let (code, answer) = if uri.path() == "/api/users/@me" {
                    me
                } else {
                    (joins.lock().unwrap().pop().unwrap_or(201), json!({}))
                };
                (AxStatus::from_u16(code).unwrap(), axum::Json(answer))
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn args(user_id: &str) -> OnboardArgs {
    OnboardArgs { access_token: TOKEN.into(), user_id: user_id.into() }
}

fn bot() -> DiscordBot {
    DiscordBot { guild_id: "771670169691881483".into(), token: Secret::new("bot-secret") }
}

async fn linked(env: &Env, id: &str) -> (Option<String>, bool) {
    sqlx::query_as("SELECT discord_id, exist_in_guild FROM `user` WHERE id = ?")
        .bind(id)
        .fetch_one(&env.core.pool)
        .await
        .unwrap()
}

#[test]
fn ids_answers_and_debug_output() {
    assert_eq!(snowflake(&json!({"id": "123456789012345678"})).unwrap(), "123456789012345678");
    for bad in [json!({}), json!({"id": 5}), json!({"id": ""}), json!({"id": "1/../x"}), json!({"id": "1".repeat(21)})]
    {
        assert!(!snowflake(&bad).unwrap_err().retryable(), "{bad}");
    }
    assert!(transient(StatusCode::TOO_MANY_REQUESTS) && transient(StatusCode::BAD_GATEWAY));
    assert!(!transient(StatusCode::UNAUTHORIZED) && !transient(StatusCode::FORBIDDEN) && !transient(StatusCode::OK));
    assert!(!format!("{:?}", args("u")).contains(TOKEN), "the token never prints");
    assert_eq!(bot_auth(&bot()), "Bot bot-secret");
}

#[tokio::test]
async fn the_user_joins_then_takes_the_discord_id_in_one_step() {
    let Some(env) = Env::new().await else { return };
    let discord_id = format!("9{}", &uuid::Uuid::new_v4().as_u128().to_string()[..17]);
    let fake = Fake::start((200, json!({"id": discord_id, "username": "asha"})), &[403, 502]).await;
    let ctx = ctx(&env, 0, |s| {
        s.discord_api = fake.url.clone();
        s.discord_bot = Some(bot());
    });
    let (user, holder) = (new_user(&env, "lane-y-discord").await, new_user(&env, "lane-y-holder").await);
    sqlx::query("UPDATE `user` SET discord_id = ?, exist_in_guild = 1 WHERE id = ?")
        .bind(&discord_id)
        .bind(&holder)
        .execute(&env.core.pool)
        .await
        .unwrap();

    let refused = OnboardUser.run(&ctx, args(&user)).await.unwrap_err();
    assert!(!refused.retryable() && refused.to_string().contains("403") && !refused.to_string().contains(TOKEN));
    assert_eq!(linked(&env, &user).await, (None, false), "a refused join changes no account");
    assert_eq!(linked(&env, &holder).await, (Some(discord_id.clone()), true));
    assert!(OnboardUser.run(&ctx, args(&user)).await.unwrap_err().retryable(), "a 502 is retried");

    OnboardUser.run(&ctx, args(&user)).await.unwrap();
    assert_eq!(linked(&env, &user).await, (Some(discord_id.clone()), true));
    assert_eq!(linked(&env, &holder).await, (None, false), "the old holder is unlinked");
    OnboardUser.run(&ctx, args(&user)).await.unwrap();
    assert_eq!(linked(&env, &user).await, (Some(discord_id.clone()), true), "a re-run is harmless");

    let seen = fake.seen();
    assert_eq!(seen[0], ("GET".into(), "/api/users/@me".into(), format!("Bearer {TOKEN}"), String::new()));
    let join = &seen[1];
    assert_eq!((join.0.as_str(), join.2.as_str()), ("PUT", "Bot bot-secret"));
    assert_eq!(join.1, format!("/api/guilds/771670169691881483/members/{discord_id}"));
    assert_eq!(serde_json::from_str::<Value>(&join.3).unwrap(), json!({"access_token": TOKEN}));
    drop_user(&env, &user).await;
    drop_user(&env, &holder).await;
}

#[tokio::test]
async fn refusals_before_and_at_discord() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start((401, json!({"message": "401: Unauthorized"})), &[]).await;
    let with_bot = ctx(&env, 0, |s| {
        s.discord_api = format!("{}/", fake.url);
        s.discord_bot = Some(bot());
    });
    let user = new_user(&env, "lane-y-refused").await;
    let e = OnboardUser.run(&with_bot, args(&uuid::Uuid::new_v4().to_string())).await.unwrap_err();
    assert!(!e.retryable() && e.to_string().contains("no such user"));
    assert!(fake.seen().is_empty(), "an unknown user calls nobody");
    let e = OnboardUser.run(&with_bot, args(&user)).await.unwrap_err();
    assert!(!e.retryable() && e.to_string().contains("401"), "a bad token is not retried");
    assert_eq!(fake.seen().len(), 1, "no join without an account");
    assert_eq!(fake.seen()[0].1, "/api/users/@me", "a trailing slash on the root is dropped");

    let no_bot = ctx(&env, 0, |s| s.discord_bot = None);
    assert!(!OnboardUser.run(&no_bot, args(&user)).await.unwrap_err().retryable());
    let dead = ctx(&env, 0, |s| {
        s.discord_api = "http://127.0.0.1:9/api".into();
        s.discord_bot = Some(bot());
    });
    let e = OnboardUser.run(&dead, args(&user)).await.unwrap_err();
    assert!(e.retryable() && !e.to_string().contains(TOKEN), "{e}");
    assert_eq!(linked(&env, &user).await, (None, false));
    drop_user(&env, &user).await;
}
