//! `mu_celery.task.onboard_user(access_token, user_id)` (job #2), queued by
//! `accounts::discord` after connect-discord exchanged the OAuth code.
//!
//! Django read the Discord account of the token (`GET /users/@me`), moved
//! that Discord id from any account holding it to the user, then added the
//! user to the guild with the bot (`PUT /guilds/{guild}/members/{id}`;
//! 200, 201 and 204 are success). Here (W5-CEL-1, -2):
//! - the guild join comes first, and both account updates happen in one
//!   transaction only after it succeeded;
//! - the Discord id must be a snowflake before it goes into a URL or a row;
//! - Discord's API root is `MULEARN_RS_DISCORD_API` and the bot is
//!   `DISCORD_GUILD_ID` with `DISCORD_BOT_TOKEN`; each call has a timeout;
//! - a network failure, 429 or 5xx is retried; any other answer is not;
//! - no log line or error carries the token.

use std::time::Duration;

use platform::config::DiscordBot;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::registry::{Ctx, Job, JobError, Registry, Retry};

/// One Discord call's limit (Django's `(5, 15)` connect and read timeouts).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(20);

/// Adds the job.
///
/// # Errors
/// The name is already taken.
pub fn add(registry: &mut Registry) -> anyhow::Result<()> {
    registry.add(OnboardUser)?;
    Ok(())
}

/// The job.
pub struct OnboardUser;

/// Its arguments.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnboardArgs {
    /// The user's OAuth token (scopes `identify guilds.join`).
    pub access_token: String,
    /// `user.id`.
    pub user_id: String,
}

impl std::fmt::Debug for OnboardArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnboardArgs").field("user_id", &self.user_id).finish_non_exhaustive()
    }
}

impl Job for OnboardUser {
    const NAME: &'static str = accounts::discord::TASK;
    const PARAMS: &'static [&'static str] = &["access_token", "user_id"];
    const DEADLINE: Duration = Duration::from_secs(60);
    const RETRY: Retry = Retry::times(3, Duration::from_secs(30));
    type Args = OnboardArgs;

    async fn run(&self, ctx: &Ctx, args: OnboardArgs) -> Result<(), JobError> {
        let settings = &ctx.core.settings;
        let bot = settings.discord_bot.as_ref().ok_or_else(|| {
            JobError::fail(anyhow::anyhow!("no Discord bot: set DISCORD_GUILD_ID and DISCORD_BOT_TOKEN"))
        })?;
        let known: Option<i32> = sqlx::query_scalar("SELECT 1 FROM `user` WHERE id = ?")
            .bind(&args.user_id)
            .fetch_optional(&ctx.core.pool)
            .await?;
        if known.is_none() {
            return Err(JobError::fail(anyhow::anyhow!("no such user")));
        }
        let discord = Discord { http: &ctx.core.http, api: settings.discord_api.trim_end_matches('/') };
        let me = discord.call(Method::GET, "/users/@me", &format!("Bearer {}", args.access_token), None).await?;
        let id = snowflake(&me)?;
        let path = format!("/guilds/{}/members/{id}", bot.guild_id);
        discord.call(Method::PUT, &path, &bot_auth(bot), Some(json!({"access_token": args.access_token}))).await?;
        link(&ctx.core.pool, &args.user_id, &id).await?;
        Ok(())
    }
}

/// The bot's `Authorization` value.
fn bot_auth(bot: &DiscordBot) -> String {
    format!("Bot {}", bot.token.expose())
}

/// Discord's API through the shared client.
struct Discord<'a> {
    http: &'a reqwest::Client,
    api: &'a str,
}

impl Discord<'_> {
    /// `method path` with `auth`: the JSON answer (`null` when empty).
    async fn call(&self, method: Method, path: &str, auth: &str, body: Option<Value>) -> Result<Value, JobError> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.api))
            .header("Authorization", auth)
            .timeout(CALL_TIMEOUT);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let answer = request.send().await.map_err(|e| JobError::retry(e.without_url()))?;
        let status = answer.status();
        if !matches!(status, StatusCode::OK | StatusCode::CREATED | StatusCode::NO_CONTENT) {
            let error = anyhow::anyhow!("Discord answered {status}");
            return Err(if transient(status) { JobError::retry(error) } else { JobError::fail(error) });
        }
        let bytes = answer.bytes().await.map_err(|e| JobError::retry(e.without_url()))?;
        Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
}

/// Whether another attempt may get a different answer: 429 or 5xx.
pub fn transient(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

/// The Discord account id of a `/users/@me` answer: 1 to 20 digits.
///
/// # Errors
/// No id, or one that is not a snowflake.
pub fn snowflake(me: &Value) -> Result<String, JobError> {
    match me.get("id").and_then(Value::as_str) {
        Some(id) if (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()) => Ok(id.to_owned()),
        _ => Err(JobError::fail(anyhow::anyhow!("Discord sent no account id"))),
    }
}

/// Moves Discord id `discord_id` to `user_id`: unlinks any other account
/// holding it, then links the user as in the guild, in one transaction
/// (`discord_id` is unique, so the unlink goes first).
///
/// # Errors
/// A query fails.
pub async fn link(pool: &sqlx::MySqlPool, user_id: &str, discord_id: &str) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE `user` SET discord_id = NULL, exist_in_guild = 0 WHERE discord_id = ? AND id <> ?")
        .bind(discord_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE `user` SET discord_id = ?, exist_in_guild = 1 WHERE id = ?")
        .bind(discord_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[cfg(test)]
#[path = "discord_tests.rs"]
mod tests;
