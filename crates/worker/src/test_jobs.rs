//! Handlers that exist only in tests, to prove the pipeline. Each writes
//! what it does to a shared [`Log`].
#![allow(clippy::unused_async_trait_impl, reason = "test handlers keep the shape real handlers have")]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;

use crate::registry::{Ctx, Job, JobError, NoArgs, Retry};

/// What the test handlers did, in order.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    pub fn push(&self, line: String) {
        self.0.lock().unwrap().push(line);
    }

    pub fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    pub fn count(&self, line: &str) -> usize {
        self.0.lock().unwrap().iter().filter(|l| *l == line).count()
    }
}

/// `worker_test.echo(text, data, items, flag=False)`: the task the Celery
/// cross-check sends.
pub struct Echo(pub Log);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EchoData {
    n: i64,
    s: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EchoArgs {
    text: String,
    data: EchoData,
    items: Vec<i64>,
    #[serde(default)]
    flag: bool,
}

impl Job for Echo {
    const NAME: &'static str = "worker_test.echo";
    const PARAMS: &'static [&'static str] = &["text", "data", "items", "flag"];
    const DEADLINE: Duration = Duration::from_secs(5);
    const RETRY: Retry = Retry::NEVER;
    type Args = EchoArgs;

    async fn run(&self, ctx: &Ctx, a: EchoArgs) -> Result<(), JobError> {
        assert_ne!(ctx.task_id, "");
        self.0.push(format!("echo {} {} {} {:?} {}", a.text, a.data.n, a.data.s, a.items, a.flag));
        Ok(())
    }
}

/// `worker_test.sleep(ms)`: sleeps; its deadline is 500 ms.
pub struct Sleep(pub Log);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SleepArgs {
    ms: u64,
}

impl Job for Sleep {
    const NAME: &'static str = "worker_test.sleep";
    const PARAMS: &'static [&'static str] = &["ms"];
    const DEADLINE: Duration = Duration::from_millis(500);
    const RETRY: Retry = Retry::NEVER;
    type Args = SleepArgs;

    async fn run(&self, _: &Ctx, a: SleepArgs) -> Result<(), JobError> {
        self.0.push(format!("start {}", a.ms));
        tokio::time::sleep(Duration::from_millis(a.ms)).await;
        self.0.push(format!("done {}", a.ms));
        Ok(())
    }
}

/// `worker_test.gate()`: never finishes while `block`.
pub struct Gate {
    pub log: Log,
    pub block: bool,
}

impl Job for Gate {
    const NAME: &'static str = "worker_test.gate";
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = Duration::from_secs(60);
    const RETRY: Retry = Retry::NEVER;
    type Args = NoArgs;

    async fn run(&self, _: &Ctx, _: NoArgs) -> Result<(), JobError> {
        self.log.push("start".into());
        if self.block {
            std::future::pending::<()>().await;
        }
        self.log.push("done".into());
        Ok(())
    }
}

/// `worker_test.flaky()`: fails its first `fails` attempts; up to two
/// retries, 100 ms apart. `fatal` failures are never retried.
pub struct Flaky {
    pub log: Log,
    pub fails: u32,
    pub fatal: bool,
    pub tries: AtomicU32,
}

impl Flaky {
    pub fn new(log: &Log, fails: u32, fatal: bool) -> Self {
        Self { log: log.clone(), fails, fatal, tries: AtomicU32::new(0) }
    }
}

impl Job for Flaky {
    const NAME: &'static str = "worker_test.flaky";
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = Duration::from_secs(5);
    const RETRY: Retry = Retry::times(2, Duration::from_millis(100));
    type Args = NoArgs;

    async fn run(&self, ctx: &Ctx, _: NoArgs) -> Result<(), JobError> {
        let n = self.tries.fetch_add(1, Ordering::SeqCst);
        self.log.push(format!("try {n} retries {}", ctx.retries));
        if n >= self.fails {
            return Ok(());
        }
        let error = anyhow::anyhow!("try {n} failed");
        Err(if self.fatal { JobError::fail(error) } else { JobError::retry(error) })
    }
}

/// `worker_test.panic()`: panics.
pub struct Panic;

impl Job for Panic {
    const NAME: &'static str = "worker_test.panic";
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = Duration::from_secs(5);
    const RETRY: Retry = Retry::times(3, Duration::from_millis(10));
    type Args = NoArgs;

    async fn run(&self, _: &Ctx, _: NoArgs) -> Result<(), JobError> {
        panic!("worker_test.panic ran");
    }
}

/// `worker_test.single()`: exclusive, runs 300 ms.
pub struct Single(pub Log);

impl Job for Single {
    const NAME: &'static str = "worker_test.single";
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = Duration::from_secs(5);
    const RETRY: Retry = Retry::NEVER;
    const EXCLUSIVE: bool = true;
    type Args = NoArgs;

    async fn run(&self, _: &Ctx, _: NoArgs) -> Result<(), JobError> {
        self.0.push("start".into());
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.0.push("done".into());
        Ok(())
    }
}

/// `worker_test.tick()`: the scheduler tests' job.
pub struct Tick;

impl Job for Tick {
    const NAME: &'static str = "worker_test.tick";
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = Duration::from_secs(5);
    const RETRY: Retry = Retry::NEVER;
    type Args = NoArgs;

    async fn run(&self, _: &Ctx, _: NoArgs) -> Result<(), JobError> {
        Ok(())
    }
}
