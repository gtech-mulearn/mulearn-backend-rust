//! Linking the caller's Discord account: `GET connect-discord/start/` and
//! `GET connect-discord/`.
//!
//! `start/` (new) answers Discord's authorize URL with a signed OAuth
//! `state` bound to the caller, valid ten minutes. Discord sends the user
//! back to the dashboard's `/dashboard/connect-discord?code=…&state=…`,
//! which calls `connect-discord/` with both. Rust checks the state,
//! exchanges the code for an access token at Discord, as Django did, and
//! queues Django's `onboard_user(access_token, user_id)` Celery task, which
//! joins the user to the guild and saves their Discord id.
//!
//! W2-REG-26: Django took any `code`, so a logged-in user could be sent a
//! link that tied someone else's Discord account to theirs; the state
//! closes that, and the dashboard must fetch the URL from `start/` before
//! this route serves it. W2-REG-35: a user may try ten codes an hour (each
//! is a call to Discord), and a queue that cannot take the task answers
//! 503 (Django: 500). W2-REG-27 (in part): the task's `argsrepr` hides the
//! token from Celery's logs.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::Core;
use platform::auth::AuthUser;
use platform::celery::Task;
use platform::config::DiscordApp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_last;
use platform::signed;
use platform::throttle::{Limiter, Rate};
use serde_json::{Value, json};

use crate::AccountsState;

/// Where the user grants the link.
pub const AUTHORIZE: &str = "https://discord.com/oauth2/authorize";

/// What `onboard_user` needs: the user's id and the right to add them to
/// the guild.
pub const SCOPES: &str = "identify guilds.join";

/// The Celery task.
pub const TASK: &str = "mu_celery.task.onboard_user";

/// Seconds a state stays valid.
pub const STATE_TTL: i64 = 600;

/// The state's purpose.
const PURPOSE: &str = "connect-discord";

/// No code (Django's).
pub const NO_CODE: &str = "Invalid or no token given";

/// A missing, foreign or expired state.
pub const BAD_STATE: &str = "This Discord link has expired or was not started here. Please connect again.";

/// Discord did not answer, or the app or queue is not there (Django's).
pub const UNAVAILABLE: &str = "Discord is temporarily unavailable. Please try again.";

/// Discord refused the code (Django's).
pub const NO_TOKEN: &str = "Failed to get access token";

/// The task is queued (Django's).
pub const QUEUED: &str = "You will be added to the discord server soon";

/// Codes tried per user.
pub const RATE: Rate = Rate::per_hour(10);

/// The exchange's deadline: Django's 3 s to connect and 10 s to read.
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(13);

/// The per-user limit, `factor` times [`RATE`].
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("register_connect_discord", RATE.times(factor))
}

/// Where Discord sends the user back: the dashboard page that calls
/// `connect-discord/` (Django's `redirect_uri`).
pub fn redirect_uri(core: &Core) -> String {
    format!("{}/dashboard/connect-discord", core.settings.fr_domain_name)
}

/// A state for `user`, valid until `now` + [`STATE_TTL`].
pub fn state(core: &Core, user: &str, now: i64) -> String {
    signed::seal(&core.settings.secret_key, PURPOSE, user, now + STATE_TTL)
}

fn app(core: &Core) -> ApiResult<&DiscordApp> {
    core.settings.discord_app.as_ref().ok_or_else(|| ApiError::Unavailable(UNAVAILABLE.into()))
}

/// `GET connect-discord/start/`: `{url}`, Discord's authorize page for the
/// caller.
pub async fn start(State(st): State<AccountsState>, user: AuthUser) -> ApiResult<Response> {
    let app = app(&st.core)?;
    let url = form_urlencoded::Serializer::new(format!("{AUTHORIZE}?"))
        .append_pair("client_id", &app.client_id)
        .append_pair("redirect_uri", &redirect_uri(&st.core))
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPES)
        .append_pair("state", &state(&st.core, user.id(), chrono::Utc::now().timestamp()))
        .finish();
    Ok(envelope::ok(&json!({ "url": url })))
}

/// `GET connect-discord/?code=…&state=…`.
pub async fn connect(State(st): State<AccountsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let code = query_last(raw.as_deref(), "code").filter(|c| !c.is_empty()).ok_or_else(|| ApiError::bad(NO_CODE))?;
    let given = query_last(raw.as_deref(), "state").unwrap_or_default();
    let now = chrono::Utc::now().timestamp();
    if !signed::check(&st.core.settings.secret_key, PURPOSE, user.id(), &given, now) {
        return Err(ApiError::bad(BAD_STATE));
    }
    st.discord.check(user.id())?;
    let token = exchange(&st.core, app(&st.core)?, &code).await?;
    let task = Task::new(TASK, vec![json!(token), json!(user.id())]).hidden();
    if let Err(err) = st.core.celery.send(&task).await {
        tracing::warn!(error = %err, "onboard_user not queued");
        return Err(ApiError::Unavailable(UNAVAILABLE.into()));
    }
    Ok(envelope::ok_message(QUEUED))
}

/// Discord's access token for `code`: [`UNAVAILABLE`] when Discord does not
/// answer, [`NO_TOKEN`] for any answer but a 200 with a token.
async fn exchange(core: &Core, app: &DiscordApp, code: &str) -> ApiResult<String> {
    let form = form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", &app.client_id)
        .append_pair("client_secret", app.client_secret.expose())
        .append_pair("grant_type", "authorization_code")
        .append_pair("code", code)
        .append_pair("redirect_uri", &redirect_uri(core))
        .finish();
    let res = core
        .http
        .post(format!("{}/oauth2/token", core.settings.discord_api))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form)
        .timeout(DEADLINE)
        .send()
        .await
        .map_err(|err| {
            tracing::warn!(error = %err, "discord token exchange failed");
            ApiError::bad(UNAVAILABLE)
        })?;
    if res.status() != 200 {
        return Err(ApiError::bad(NO_TOKEN));
    }
    let body: Value = res.json().await.unwrap_or_default();
    body["access_token"].as_str().filter(|t| !t.is_empty()).map(str::to_owned).ok_or_else(|| ApiError::bad(NO_TOKEN))
}
