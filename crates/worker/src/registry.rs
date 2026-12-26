//! Task names and their handlers (W5-CEL-6).
//!
//! Django registered a task only when something happened to import its
//! module in the worker: the include list, or the URL check importing every
//! view (discovery D §2.2). Nine scheduled jobs were never imported and
//! never ran (W5-CEL-5). Here every handler is added by hand to one
//! [`Registry`] ([`crate::jobs::registry`]), the worker logs the names it
//! serves at start, and it refuses to start when a schedule entry names a
//! task it does not serve ([`Registry::check`]).
//!
//! A handler is a [`Job`]: a name, its Python parameter names, a deadline
//! (W5-CEL-11), a retry policy and typed arguments that refuse anything
//! else (W5-CEL-2).

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use platform::Core;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::queue::Queue;
use crate::schedule::Entry;

/// What a handler sees besides its arguments.
#[derive(Clone)]
pub struct Ctx {
    /// Shared dependencies (pool, broker, caches, HTTP client).
    pub core: Core,
    /// The task id, also the `request_id` of its log lines.
    pub task_id: String,
    /// Earlier attempts.
    pub retries: u32,
    /// The worker's queue, for follow-up work ([`Queue::enqueue`]).
    pub queue: Queue,
}

/// One kind of task.
pub trait Job: Send + Sync + 'static {
    /// The task's name as producers write it (`mu_celery.task.send_email`,
    /// `mulearn_rs.vouchers.send_voucher_mail`).
    const NAME: &'static str;
    /// The Python parameter names, in order. Positional arguments bind to
    /// them first, then keyword arguments by name, as `task(*args,
    /// **kwargs)` binds them; extra positional or unknown keyword arguments
    /// refuse the message ([`bind`]).
    const PARAMS: &'static [&'static str];
    /// How long one run may take. Past it the run is cancelled and counts as
    /// a failure that [`Job::RETRY`] may retry (W5-CEL-11).
    const DEADLINE: Duration;
    /// When a failed run is tried again.
    const RETRY: Retry;
    /// At most one run at a time across every instance (W5-CEL-12): the run
    /// holds a MySQL `GET_LOCK` on its own connection, and a run that finds
    /// the lock held is skipped. A crashed run's lock goes with its
    /// connection.
    const EXCLUSIVE: bool = false;
    /// The arguments, a struct with `#[serde(deny_unknown_fields)]` whose
    /// field types refuse any other shape (W5-CEL-2).
    type Args: DeserializeOwned + Send + 'static;

    /// Runs once. The error is logged: it must not carry argument values
    /// (W5-CEL-1).
    fn run(&self, ctx: &Ctx, args: Self::Args) -> impl Future<Output = Result<(), JobError>> + Send;
}

/// The arguments of a job started with none, as every scheduled job is.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

/// When a failed run is tried again: Celery's `max_retries` and
/// `default_retry_delay`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    /// Retries after the first attempt.
    pub max: u32,
    /// Wait before each retry.
    pub delay: Duration,
}

impl Retry {
    /// No retry.
    pub const NEVER: Self = Self { max: 0, delay: Duration::ZERO };

    /// Up to `max` retries, `delay` apart.
    pub const fn times(max: u32, delay: Duration) -> Self {
        Self { max, delay }
    }

    /// The wait before the next attempt after a failed run that had
    /// `retries` earlier attempts, or `None` when no retry is left.
    ///
    /// ```
    /// use std::time::Duration;
    /// use worker::registry::Retry;
    /// let r = Retry::times(3, Duration::from_secs(60));
    /// assert_eq!((r.after(0), r.after(2), r.after(3)), (Some(Duration::from_secs(60)), Some(Duration::from_secs(60)), None));
    /// assert_eq!(Retry::NEVER.after(0), None);
    /// ```
    pub fn after(&self, retries: u32) -> Option<Duration> {
        (retries < self.max).then_some(self.delay)
    }
}

/// A failed run: whether another attempt may help, and why (logged).
#[derive(Debug)]
pub struct JobError {
    error: anyhow::Error,
    retry: bool,
}

impl JobError {
    /// A failure worth another attempt under [`Job::RETRY`].
    pub fn retry(error: impl Into<anyhow::Error>) -> Self {
        Self { error: error.into(), retry: true }
    }

    /// A failure no attempt can fix.
    pub fn fail(error: impl Into<anyhow::Error>) -> Self {
        Self { error: error.into(), retry: false }
    }

    /// Whether another attempt may help.
    pub fn retryable(&self) -> bool {
        self.retry
    }
}

/// `?` on a database or outside-service error: worth another attempt.
impl<E: Into<anyhow::Error>> From<E> for JobError {
    fn from(error: E) -> Self {
        Self::retry(error)
    }
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.error)
    }
}

/// Why a message's arguments were refused; never names a value (W5-CEL-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ArgsRefused {
    /// More positional arguments than parameters.
    #[error("too many positional arguments")]
    TooMany,
    /// A keyword argument that names no parameter.
    #[error("unknown keyword argument")]
    Unknown,
    /// A parameter given both by position and by name.
    #[error("an argument given twice")]
    Twice,
    /// The bound arguments do not fit the job's types.
    #[error("arguments of the wrong shape")]
    Shape,
}

/// Binds `args` and `kwargs` to `params` as Python binds a call, then reads
/// them as `T`.
///
/// ```
/// use serde_json::{json, Map};
/// #[derive(serde::Deserialize, Debug, PartialEq)]
/// #[serde(deny_unknown_fields)]
/// struct Args { record_id: u64, url: String, #[serde(default)] field: Option<String> }
/// let params = &["record_id", "url", "field"];
/// let kwargs: Map<_, _> = [("field".to_owned(), json!("poster"))].into_iter().collect();
/// let args: Args = worker::registry::bind(params, vec![json!(7), json!("https://x")], kwargs).unwrap();
/// assert_eq!(args, Args { record_id: 7, url: "https://x".into(), field: Some("poster".into()) });
/// assert!(worker::registry::bind::<Args>(params, vec![json!("7"), json!("u")], Map::new()).is_err());
/// ```
pub fn bind<T: DeserializeOwned>(
    params: &[&str],
    args: Vec<Value>,
    kwargs: Map<String, Value>,
) -> Result<T, ArgsRefused> {
    if args.len() > params.len() {
        return Err(ArgsRefused::TooMany);
    }
    let mut named: Map<String, Value> = params.iter().map(|p| (*p).to_owned()).zip(args).collect();
    for (key, value) in kwargs {
        if !params.contains(&key.as_str()) {
            return Err(ArgsRefused::Unknown);
        }
        if named.insert(key, value).is_some() {
            return Err(ArgsRefused::Twice);
        }
    }
    serde_json::from_value(Value::Object(named)).map_err(|_| ArgsRefused::Shape)
}

/// A started run.
pub(crate) type Run = Pin<Box<dyn Future<Output = Result<(), JobError>> + Send + 'static>>;

/// A [`Job`] with its types erased, as the consumer calls it.
pub(crate) trait Dispatch: Send + Sync {
    fn deadline(&self) -> Duration;
    fn retry(&self) -> Retry;
    fn exclusive(&self) -> bool;
    /// Whether the job takes a call with no arguments (a schedule entry's).
    fn takes_no_args(&self) -> bool;
    /// Binds the arguments and returns the run, ready to spawn.
    fn start(&self, ctx: Ctx, args: Vec<Value>, kwargs: Map<String, Value>) -> Result<Run, ArgsRefused>;
}

struct Erased<J>(Arc<J>);

impl<J: Job> Dispatch for Erased<J> {
    fn deadline(&self) -> Duration {
        J::DEADLINE
    }

    fn retry(&self) -> Retry {
        J::RETRY
    }

    fn exclusive(&self) -> bool {
        J::EXCLUSIVE
    }

    fn takes_no_args(&self) -> bool {
        bind::<J::Args>(J::PARAMS, Vec::new(), Map::new()).is_ok()
    }

    fn start(&self, ctx: Ctx, args: Vec<Value>, kwargs: Map<String, Value>) -> Result<Run, ArgsRefused> {
        let args = bind::<J::Args>(J::PARAMS, args, kwargs)?;
        let job = Arc::clone(&self.0);
        Ok(Box::pin(async move { job.run(&ctx, args).await }))
    }
}

/// Every task this worker serves, by name.
#[derive(Default)]
pub struct Registry {
    jobs: BTreeMap<&'static str, Arc<dyn Dispatch>>,
}

impl Registry {
    /// Adds `job` under [`Job::NAME`].
    ///
    /// # Errors
    /// The name is already taken.
    pub fn add<J: Job>(&mut self, job: J) -> anyhow::Result<&mut Self> {
        if self.jobs.contains_key(J::NAME) {
            bail!("task {} registered twice", J::NAME);
        }
        self.jobs.insert(J::NAME, Arc::new(Erased(Arc::new(job))));
        Ok(self)
    }

    /// The names served, sorted.
    pub fn names(&self) -> Vec<&'static str> {
        self.jobs.keys().copied().collect()
    }

    /// The handler of `task`, with its name as a `'static` metric label.
    pub(crate) fn get(&self, task: &str) -> Option<(&'static str, &Arc<dyn Dispatch>)> {
        self.jobs.get_key_value(task).map(|(name, job)| (*name, job))
    }

    /// Refuses a schedule this registry cannot run: an entry naming a task
    /// not served or one that needs arguments, a job scheduled twice, or an
    /// entry whose timing is not a whole number of slots an hour or a day.
    ///
    /// # Errors
    /// The first problem found.
    pub fn check(&self, schedule: &[Entry]) -> anyhow::Result<()> {
        for (i, entry) in schedule.iter().enumerate() {
            let Some((_, job)) = self.get(entry.job) else { bail!("scheduled task {} is not registered", entry.job) };
            if !job.takes_no_args() {
                bail!("scheduled task {} needs arguments", entry.job);
            }
            if !entry.every.is_valid() {
                bail!("scheduled task {}: bad timing {:?}", entry.job, entry.every);
            }
            if schedule[..i].iter().any(|e| e.job == entry.job) {
                bail!("task {} scheduled twice", entry.job);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
