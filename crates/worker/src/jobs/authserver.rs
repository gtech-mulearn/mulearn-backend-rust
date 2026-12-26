//! authserver's maintenance jobs (W5-CEL-17, discovery D Q8), ported from
//! mulearnbackend's `feat/futuremug-sso` branch
//! (`mu_celery/auth_token_cleanup_cron.py`, `mu_celery/auth_session_tasks.py`,
//! `utils/authserver_client.py`), where a revert had dropped them.
//!
//! They are registered but stay off: neither belongs in
//! `MULEARN_RS_WORKER_SCHEDULE` until that branch and authserver's internal
//! API are live. Each calls `{AUTH_DOMAIN}/api/v1/internal/…` with the
//! `protectionKey` header (`PROTECTED_API_KEY`) through the shared HTTP
//! client, [`TIMEOUT`] per call, and refuses to run without both settings.
//! They change another service, so they have no dry run. One run at a time
//! (Django's cache locks).

use std::future::Future;
use std::time::Duration;

use anyhow::anyhow;
use platform::Core;
use serde_json::{Map, Value, json};

use super::sweep::Counts;
use crate::registry::{Ctx, Job, JobError, NoArgs, Retry};

/// One call's limit: Django's `(3, 10)` connect and read timeouts.
pub const TIMEOUT: Duration = Duration::from_secs(13);

/// A job that calls another service: it runs, or it does not. Nothing
/// can roll a call back, so its dry run, when it has one, calls nothing.
pub trait Remote: Default + Send + Sync + 'static {
    /// The Celery task name.
    const NAME: &'static str;
    /// How long a run may take.
    const DEADLINE: Duration;
    /// Whether it has a dry run ([`Remote::rehearse`]).
    const DRY_RUN: bool = false;

    /// One run.
    fn sweep(&self, core: &Core) -> impl Future<Output = Result<Counts, JobError>> + Send;

    /// One run that changes and calls nothing and only counts and logs
    /// what it would do (`mulearn-worker run <job> --dry-run`).
    fn rehearse(&self, core: &Core) -> impl Future<Output = Result<Counts, JobError>> + Send {
        let _ = core;
        async { Err(JobError::fail(anyhow!("{} has no dry run", Self::NAME))) }
    }
}

/// A [`Remote`] as the worker's handler: no arguments, no retry (the next
/// slot tries again), one run at a time.
#[derive(Default)]
pub struct Call<R>(pub R);

impl<R: Remote> Job for Call<R> {
    const NAME: &'static str = R::NAME;
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = R::DEADLINE;
    const RETRY: Retry = Retry::NEVER;
    const EXCLUSIVE: bool = true;
    type Args = NoArgs;

    async fn run(&self, ctx: &Ctx, _: NoArgs) -> Result<(), JobError> {
        let counts = self.0.sweep(&ctx.core).await?;
        tracing::info!(job = R::NAME, %counts, "scheduled job done");
        Ok(())
    }
}

/// authserver could not be reached or answered something unusable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unavailable;

/// Refuses to run without `AUTH_DOMAIN` and `PROTECTED_API_KEY`.
fn configured(core: &Core) -> Result<(), JobError> {
    if core.settings.auth_domain.trim().is_empty() || core.settings.protected_api_key.is_none() {
        return Err(JobError::fail(anyhow!("AUTH_DOMAIN and PROTECTED_API_KEY must be set")));
    }
    Ok(())
}

/// `POST {AUTH_DOMAIN}/api/v1/internal/{path}` with `body`: the status and
/// the JSON object answered. 4xx answers are returned, as Django's client
/// returned them.
///
/// # Errors
/// [`Unavailable`] for a network failure, a body that is not a JSON object,
/// or a 5xx other than 503.
pub async fn call(core: &Core, path: &str, body: &Value) -> Result<(u16, Map<String, Value>), Unavailable> {
    let key = core.settings.protected_api_key.as_ref().ok_or(Unavailable)?;
    let url = format!("{}/api/v1/internal/{path}", core.settings.auth_domain.trim_end_matches('/'));
    let res = core
        .http
        .post(url)
        .timeout(TIMEOUT)
        .header("protectionKey", key.expose())
        .json(body)
        .send()
        .await
        .map_err(|_| Unavailable)?;
    let status = res.status().as_u16();
    let bytes = res.bytes().await.map_err(|_| Unavailable)?;
    let Ok(Value::Object(map)) = serde_json::from_slice(&bytes) else { return Err(Unavailable) };
    if status >= 500 && status != 503 {
        return Err(Unavailable);
    }
    Ok((status, map))
}

/// Python's truth of a JSON value (`if body.get("more")`).
///
/// ```
/// use serde_json::json;
/// use worker::jobs::authserver::truthy;
/// assert!(truthy(Some(&json!(true))) && truthy(Some(&json!(2))) && truthy(Some(&json!("x"))) && truthy(Some(&json!([0]))));
/// assert!(!truthy(None) && !truthy(Some(&json!(null))) && !truthy(Some(&json!(0))) && !truthy(Some(&json!(""))) && !truthy(Some(&json!({}))));
/// ```
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `clear_expired_auth_tokens`, hourly at :50: asks authserver to delete
/// expired OAuth tokens, [`LIMIT_PER_CALL`] rows a call, again while it
/// reports more, at most [`MAX_ROUNDS`] calls a run. An unreachable or
/// refusing authserver ends the run; the next hour tries again.
#[derive(Default)]
pub struct ClearTokens;

/// Calls per run.
pub const MAX_ROUNDS: usize = 10;
/// Rows per call.
pub const LIMIT_PER_CALL: u64 = 1000;

impl Remote for ClearTokens {
    const NAME: &'static str = "mu_celery.auth_token_cleanup_cron.clear_expired_auth_tokens";
    const DEADLINE: Duration = Duration::from_secs(300);

    async fn sweep(&self, core: &Core) -> Result<Counts, JobError> {
        configured(core)?;
        let mut counts = Counts::default();
        let mut deleted = 0_u64;
        for _ in 0..MAX_ROUNDS {
            match call(core, "maintenance/cleartokens/", &json!({"limit": LIMIT_PER_CALL})).await {
                Ok((200, body)) => {
                    counts.add("calls", 1_u64);
                    let rows = body.get("deleted").and_then(Value::as_object);
                    deleted += rows.map_or(0, |r| r.values().filter_map(Value::as_u64).sum());
                    if !truthy(body.get("more")) {
                        break;
                    }
                }
                Ok((status, _)) => {
                    tracing::error!(status, "auth token cleanup: authserver refused the call");
                    counts.add("refused", 1_u64);
                    break;
                }
                Err(Unavailable) => {
                    tracing::error!("auth token cleanup: authserver unavailable");
                    counts.add("unavailable", 1_u64);
                    break;
                }
            }
        }
        counts.add("deleted", deleted);
        Ok(counts)
    }
}

/// The Redis keys of the pending revocations, on Django's cache Redis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revocations {
    /// Sorted set: user id, scored by its last attempt (Unix seconds).
    pub queue: String,
    /// Hash: user id to when it first went pending.
    pub since: String,
}

impl Default for Revocations {
    /// Django's keys (`QUEUE_KEY`, `SINCE_KEY`).
    fn default() -> Self {
        Self { queue: "auth:session_revoke_queue".into(), since: "auth:session_revoke_since".into() }
    }
}

/// Users tried per run.
pub const SWEEP_BATCH: isize = 200;
/// Pending longer than this is logged as an error on every attempt.
pub const ALERT_AFTER_SECS: i64 = 3600;

/// How one revocation went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Done,
    Failed,
    Unavailable,
}

impl Revocations {
    /// One `sessions/revoke/` call for `user`; a confirmed revocation or an
    /// unknown user leaves the pending set.
    async fn revoke_once(
        &self,
        core: &Core,
        redis: &mut redis::aio::ConnectionManager,
        user: &str,
    ) -> Result<Outcome, JobError> {
        let outcome = match call(core, "sessions/revoke/", &json!({"user_id": user})).await {
            Err(Unavailable) => return Ok(Outcome::Unavailable),
            Ok((200, body)) if truthy(body.get("sessions_revoked")) => {
                tracing::info!(user_id = user, "sessions revoked");
                Outcome::Done
            }
            Ok((404, _)) => {
                tracing::error!(user_id = user, "session revocation: user not found in authserver");
                Outcome::Done
            }
            Ok(_) => return Ok(Outcome::Failed),
        };
        redis::pipe().atomic().zrem(&self.queue, user).hdel(&self.since, user).query_async::<()>(redis).await?;
        Ok(outcome)
    }
}

/// `retry_pending_session_revocations`, every 15 minutes: tries the
/// [`SWEEP_BATCH`] least recently tried pending "sign out everywhere"
/// requests again. A failure goes to the back of the line; one pending for
/// over an hour is logged as an error; an unreachable authserver ends the
/// run. Counts what is still pending.
impl Remote for Revocations {
    const NAME: &'static str = "mu_celery.auth_session_tasks.retry_pending_session_revocations";
    const DEADLINE: Duration = Duration::from_secs(600);

    async fn sweep(&self, core: &Core) -> Result<Counts, JobError> {
        configured(core)?;
        let Some(mut redis) = core.django_cache.connection() else {
            return Err(JobError::fail(anyhow!("the Django cache Redis is not configured")));
        };
        let now = chrono::Utc::now().timestamp();
        let batch: Vec<String> =
            redis::cmd("ZRANGE").arg(&self.queue).arg(0).arg(SWEEP_BATCH - 1).query_async(&mut redis).await?;
        let mut counts = Counts::default();
        for user in &batch {
            let outcome = self.revoke_once(core, &mut redis, user).await?;
            if outcome == Outcome::Done {
                counts.add("revoked", 1_u64);
                continue;
            }
            redis::cmd("ZADD").arg(&self.queue).arg("XX").arg(now).arg(user).query_async::<i64>(&mut redis).await?;
            let since: Option<i64> = redis::cmd("HGET").arg(&self.since).arg(user).query_async(&mut redis).await?;
            if let Some(since) = since.filter(|s| now - s > ALERT_AFTER_SECS) {
                tracing::error!(
                    user_id = %user,
                    minutes = (now - since) / 60,
                    "sessions still not revoked after a password reset; revoke them from the admin console"
                );
            }
            if outcome == Outcome::Unavailable {
                tracing::warn!("session revocation sweep stopped: authserver unavailable");
                counts.add("unavailable", 1_u64);
                break;
            }
            counts.add("failed", 1_u64);
        }
        let left: u64 = redis::cmd("ZCARD").arg(&self.queue).query_async(&mut redis).await?;
        counts.add("pending", left);
        Ok(counts)
    }
}
