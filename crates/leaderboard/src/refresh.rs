//! Keeps the current [`Snapshot`] fresh.
//!
//! One task per process rebuilds the boards every `interval` (and at once
//! when a request notices the month changed). Readers get the last complete
//! snapshot without locks; a failed rebuild keeps serving the previous one.
//! Until the first build finishes, readers wait (bounded) instead of each
//! running the board queries themselves, so there is no cache stampede.
//! The task ends once the pool is closed (shutdown), instead of retrying
//! against it forever.

use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use chrono::Utc;
use platform::ApiError;
use platform::media::MediaStore;
use sqlx::MySqlPool;
use tokio::sync::{Notify, watch};

use crate::snapshot::Snapshot;

/// Owner of the current snapshot.
#[derive(Debug)]
pub struct Boards {
    current: ArcSwapOption<Snapshot>,
    ready: watch::Sender<bool>,
    kick: Notify,
}

impl Boards {
    /// Starts the refresh task.
    pub fn start(pool: MySqlPool, media: MediaStore, interval: Duration) -> Arc<Self> {
        let (ready, _) = watch::channel(false);
        let boards = Arc::new(Self { current: ArcSwapOption::empty(), ready, kick: Notify::new() });
        tokio::spawn(run(Arc::clone(&boards), pool, media, interval));
        boards
    }

    /// A holder with a fixed snapshot and no refresh task (tests).
    pub fn fixed(snapshot: Snapshot) -> Arc<Self> {
        let (ready, _) = watch::channel(true);
        Arc::new(Self { current: ArcSwapOption::from_pointee(snapshot), ready, kick: Notify::new() })
    }

    /// The current snapshot; waits up to 60 s for the first one.
    pub async fn get(&self) -> Result<Arc<Snapshot>, ApiError> {
        if let Some(s) = self.current.load_full() {
            if s.month != Utc::now().format("%Y-%m").to_string() {
                self.kick.notify_one();
            }
            return Ok(s);
        }
        let mut rx = self.ready.subscribe();
        let wait = tokio::time::timeout(Duration::from_mins(1), rx.wait_for(|ready| *ready)).await;
        match (wait, self.current.load_full()) {
            (Ok(Ok(_)), Some(s)) => Ok(s),
            _ => Err(ApiError::internal(anyhow::anyhow!("leaderboard snapshot not ready"))),
        }
    }
}

async fn run(boards: Arc<Boards>, pool: MySqlPool, media: MediaStore, interval: Duration) {
    let mut failures = 0u32;
    loop {
        let started = std::time::Instant::now();
        match Snapshot::load(&pool, &media, Utc::now().naive_utc()).await {
            Ok(snapshot) => {
                failures = 0;
                let secs = started.elapsed().as_secs_f64();
                metrics::histogram!("mulearn_leaderboard_build_seconds").record(secs);
                tracing::info!(
                    seconds = secs,
                    students = snapshot.students.len(),
                    monthly = snapshot.students_monthly.len(),
                    "leaderboard snapshot rebuilt"
                );
                boards.current.store(Some(Arc::new(snapshot)));
                boards.ready.send_replace(true);
            }
            Err(_) if pool.is_closed() => {
                tracing::info!("the pool is closed; the leaderboard refresh stops");
                return;
            }
            Err(err) => {
                failures += 1;
                metrics::counter!("mulearn_leaderboard_build_failures_total").increment(1);
                tracing::error!(error = ?err, failures, "leaderboard snapshot rebuild failed");
            }
        }
        // Retry sooner after a failure (5 s, 10 s, ... capped at the interval).
        let wait = if failures == 0 { interval } else { (Duration::from_secs(5) * failures).min(interval) };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = boards.kick.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use platform::media::MediaStore;
    use sqlx::mysql::MySqlPoolOptions;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn readers_get_an_error_not_a_hang_when_every_rebuild_fails() {
        // Open, but nothing listens on port 1: every rebuild fails to connect.
        let pool = MySqlPoolOptions::new()
            .acquire_timeout(Duration::from_secs(1))
            .connect_lazy("mysql://nobody@127.0.0.1:1/none")
            .unwrap();
        let boards = Boards::start(pool, MediaStore::new("/nonexistent", ""), Duration::from_secs(60));
        // Rebuilds fail and back off (5 s, 10 s, ...) while the reader waits its 60 s.
        let err = boards.get().await.unwrap_err();
        assert!(matches!(err, ApiError::Internal(_)), "{err:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn the_refresh_ends_once_the_pool_is_closed() {
        let pool = MySqlPoolOptions::new().connect_lazy("mysql://nobody@127.0.0.1:1/none").unwrap();
        pool.close().await;
        let boards = Boards::fixed(Snapshot::default());
        let media = MediaStore::new("/nonexistent", "");
        // Without the stop it would retry every 5 s, 10 s, ... and never return.
        tokio::time::timeout(Duration::from_mins(1), run(boards, pool, media, Duration::from_secs(60)))
            .await
            .expect("the refresh task returned");
    }

    #[tokio::test]
    async fn a_stale_month_wakes_the_refresher() {
        let boards = Boards::fixed(Snapshot { month: "1999-01".into(), ..Default::default() });
        assert_eq!(boards.get().await.unwrap().month, "1999-01", "the old snapshot is still served");
        tokio::time::timeout(Duration::from_millis(50), boards.kick.notified())
            .await
            .expect("the refresher was asked to rebuild");
    }
}
