//! `mu_celery.push_tasks.send_activity_push(notif_type, category,
//! user_ids, title, body, route, dedupe_key, data=None, variant=None)`
//! (job #3), queued by `notify::dispatch` for an in-app notification that
//! also goes out as push.
//!
//! Each chunk of `chunk_size` users is delivered (quiet hours defer). A
//! chunk over the send budget is queued again on the worker's list after
//! the wait; users in quiet hours are queued again, grouped by the hour
//! their window ends, rounded up (W5-CEL-7). Re-runs are safe: a user
//! with a `sent` or `failed` row under the key is skipped.

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::celery::Task;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::deliver::{Delivered, Message, Options, Plan, deliver};
use super::policy::{Checks, Source, defer_hour};
use super::{SharedFcm, after, chunk_size, config, fcm, requeue};
use crate::registry::{Ctx, Job, JobError, Retry};

/// The job.
pub struct SendActivityPush {
    /// The shared FCM client.
    pub fcm: SharedFcm,
}

/// Its arguments.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityArgs {
    /// The notification type (`kind` of the rows).
    pub notif_type: String,
    /// Its category, which a user may mute.
    pub category: Option<String>,
    /// The recipients.
    pub user_ids: Vec<String>,
    /// Title.
    pub title: String,
    /// Body.
    pub body: String,
    /// App route.
    pub route: Option<String>,
    /// Dedupe key.
    pub dedupe_key: String,
    /// Extra data for the app.
    #[serde(default)]
    pub data: Option<Map<String, Value>>,
    /// Copy version.
    #[serde(default)]
    pub variant: Option<String>,
}

impl ActivityArgs {
    /// The same push for `users`.
    pub fn task(&self, users: &[String]) -> Task {
        let args = vec![
            json!(self.notif_type),
            json!(self.category),
            json!(users),
            json!(self.title),
            json!(self.body),
            json!(self.route),
            json!(self.dedupe_key),
            json!(self.data),
        ];
        let mut kwargs = Map::new();
        kwargs.insert("variant".into(), json!(self.variant));
        Task { kwargs, ..Task::new(notify::dispatch::TASK, args) }
    }
}

impl Job for SendActivityPush {
    const NAME: &'static str = notify::dispatch::TASK;
    const PARAMS: &'static [&'static str] =
        &["notif_type", "category", "user_ids", "title", "body", "route", "dedupe_key", "data", "variant"];
    const DEADLINE: Duration = Duration::from_secs(300);
    const RETRY: Retry = Retry::times(3, Duration::from_secs(60));
    type Args = ActivityArgs;

    async fn run(&self, ctx: &Ctx, args: ActivityArgs) -> Result<(), JobError> {
        let config = config(&ctx.core).await?;
        let fcm = fcm(&self.fcm, &ctx.core).await;
        let message = Message {
            title: args.title.clone(),
            body: args.body.clone(),
            route: args.route.clone(),
            data: args.data.clone().unwrap_or_default(),
            variant: args.variant.clone(),
        };
        let opts = Options {
            source: Source::Activity,
            kind: &args.notif_type,
            campaign_id: None,
            checks: Checks {
                category: args.category.as_deref(),
                respect_quiet_hours: true,
                defer_in_quiet_hours: true,
            },
        };
        for chunk in args.user_ids.chunks(chunk_size(&config["global"])) {
            let plans = chunk
                .iter()
                .map(|u| Plan { user: u.clone(), message: message.clone(), key: args.dedupe_key.clone() })
                .collect();
            let now = Utc::now();
            let done = deliver(&ctx.core, &fcm, &config, plans, &opts, now).await?;
            for (task, eta) in follow_ups(&args, chunk, done, now) {
                requeue(ctx, task, Some(eta)).await?;
            }
        }
        Ok(())
    }
}

/// What a delivered chunk leaves to do: the whole chunk again after a spent
/// budget's wait, else each group of deferred users at their hour.
pub fn follow_ups(
    args: &ActivityArgs,
    chunk: &[String],
    done: Delivered,
    now: DateTime<Utc>,
) -> Vec<(Task, DateTime<Utc>)> {
    if done.retry_after > 0 {
        return vec![(args.task(chunk), after(now, done.retry_after))];
    }
    by_hour(done.deferred).into_iter().map(|(eta, users)| (args.task(&users), eta)).collect()
}

/// Deferred users grouped by the hour their quiet hours end, rounded up.
pub fn by_hour(deferred: Vec<(String, DateTime<Utc>)>) -> BTreeMap<DateTime<Utc>, Vec<String>> {
    let mut out: BTreeMap<DateTime<Utc>, Vec<String>> = BTreeMap::new();
    for (user, eta) in deferred {
        out.entry(defer_hour(eta)).or_default().push(user);
    }
    out
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
