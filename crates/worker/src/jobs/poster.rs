//! `mu_celery.media_content_tasks.fetch_and_attach_poster(record_id, url,
//! subdir, field='poster_thumbnail', old_path=None)` (job #9), queued by
//! `media_content` after a write named an outside poster URL.
//!
//! Django downloaded the image, set it on the record, removed the old file
//! and retried any failure three times 30 s apart; its give-up log never
//! ran (W5-CEL-18). Here:
//! - only `subdir` "posters" and `field` "poster_thumbnail" are accepted,
//!   the two values the producer sends (W4-MED-1);
//! - the download goes through `platform::media::fetch` (public addresses
//!   only, each redirect checked, the size and the bytes checked), and the
//!   file is saved under a server key of the poster folder;
//! - the record keeps its poster until the download succeeded (W4-MED-5);
//!   a deleted record or one gone gets nothing and the file is discarded;
//! - the old file is deleted only when it is a key of the poster folder
//!   inside the media root, after the row changed (W4-MED-3);
//! - a connection failure, 408, 429 or 5xx is retried; a refused URL or a
//!   file that is not an image is not; the last attempt logs that it gave up.

use std::time::Duration;

use platform::media::{Fetch, FetchError, Purpose};
use serde::Deserialize;

use crate::registry::{Ctx, Job, JobError, Registry, Retry};

/// Django's retries: three, 30 s apart.
pub const RETRY: Retry = Retry::times(3, Duration::from_secs(30));

/// Adds the job with the production fetcher.
///
/// # Errors
/// The name is already taken.
pub fn add(registry: &mut Registry) -> anyhow::Result<()> {
    registry.add(FetchPoster { fetch: Fetch::public() })?;
    Ok(())
}

/// The job and the fetcher it downloads with.
pub struct FetchPoster {
    /// Public addresses only in production; tests name a local server.
    pub fetch: Fetch,
}

/// Its arguments (`media_content::poster::task`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PosterArgs {
    /// `media_content.id`.
    pub record_id: String,
    /// The outside image.
    pub url: String,
    /// Must be "posters".
    pub subdir: String,
    /// Must be "poster_thumbnail".
    #[serde(default = "poster_field")]
    pub field: String,
    /// The poster the edit replaced, when it was a key of the poster folder.
    #[serde(default)]
    pub old_path: Option<String>,
}

fn poster_field() -> String {
    "poster_thumbnail".into()
}

impl Job for FetchPoster {
    const NAME: &'static str = media_content::poster::TASK;
    const PARAMS: &'static [&'static str] = &["record_id", "url", "subdir", "field", "old_path"];
    const DEADLINE: Duration = Duration::from_secs(120);
    const RETRY: Retry = RETRY;
    type Args = PosterArgs;

    async fn run(&self, ctx: &Ctx, args: PosterArgs) -> Result<(), JobError> {
        let result = self.attach(ctx, &args).await;
        if let Err(e) = &result
            && gives_up(e, ctx.retries)
        {
            tracing::error!(record = %args.record_id, attempts = ctx.retries + 1, error = %e, "fetch_and_attach_poster: gave up");
        }
        result
    }
}

impl FetchPoster {
    async fn attach(&self, ctx: &Ctx, args: &PosterArgs) -> Result<(), JobError> {
        if args.subdir != "posters" || args.field != "poster_thumbnail" {
            return Err(JobError::fail(anyhow::anyhow!("only posters/poster_thumbnail is accepted")));
        }
        let image = self.fetch.image(&args.url, Purpose::MediaPoster).await.map_err(fetch_error)?;
        let media = &ctx.core.media;
        let saved =
            media.save(Purpose::MediaPoster, &image.bytes).await.map_err(|e| JobError::fail(anyhow::anyhow!("{e}")))?;
        let updated = sqlx::query("UPDATE media_content SET poster_thumbnail = ? WHERE id = ? AND deleted_at IS NULL")
            .bind(saved.key().as_str())
            .bind(&args.record_id)
            .execute(&ctx.core.pool)
            .await;
        let key = match updated {
            Ok(done) if done.rows_affected() == 1 => saved.keep().as_str().to_owned(),
            Ok(_) => {
                saved.discard().await;
                tracing::warn!(record = %args.record_id, "fetch_and_attach_poster: no such record");
                return Ok(());
            }
            Err(e) => {
                saved.discard().await;
                return Err(e.into());
            }
        };
        if let Err(e) = media.replaced(Purpose::MediaPoster, args.old_path.as_deref(), Some(&key)).await {
            tracing::warn!(error = %e, "fetch_and_attach_poster: the replaced poster was not deleted");
        }
        tracing::info!(record = %args.record_id, key = %key, "fetch_and_attach_poster: poster set");
        Ok(())
    }
}

/// Whether `e` on the attempt after `retries` retries is the last one
/// (W5-CEL-18): not worth retrying, or the retries are spent.
pub fn gives_up(e: &JobError, retries: u32) -> bool {
    !e.retryable() || RETRY.after(retries).is_none()
}

/// A download failure: retried only when another attempt may succeed.
pub fn fetch_error(e: FetchError) -> JobError {
    let transient =
        matches!(e, FetchError::Connection) || matches!(e, FetchError::Status(s) if s >= 500 || s == 408 || s == 429);
    if transient { JobError::retry(e) } else { JobError::fail(e) }
}

#[cfg(test)]
#[path = "poster_tests.rs"]
mod tests;
