//! Values built once and kept in a `moka` cache: requests that ask for the
//! same key together share one build, and a failed build is not stored.

use std::fmt::Display;
use std::future::Future;
use std::hash::Hash;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use moka::future::Cache;

use crate::envelope::{self, ApiError, ApiResult};

/// The cached value of `key`, or `build`'s. A failed build answers 500,
/// its error logged under `label`.
///
/// # Errors
/// The build's error, as an internal error.
pub async fn get_or_build<K, V, E, F>(cache: &Cache<K, V>, key: K, label: &str, build: F) -> ApiResult<V>
where
    K: Hash + Eq + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
    E: Display + Send + Sync + 'static,
    F: Future<Output = Result<V, E>>,
{
    cache.try_get_with(key, build).await.map_err(|e: Arc<E>| ApiError::internal(anyhow::anyhow!("{label}: {e}")))
}

/// A 200 with the cached envelope bytes of `key`, built by `build` on a miss.
///
/// # Errors
/// The build's error, as an internal error.
pub async fn envelope<K, E, F>(cache: &Cache<K, Bytes>, key: K, label: &str, build: F) -> ApiResult<Response>
where
    K: Hash + Eq + Send + Sync + 'static,
    E: Display + Send + Sync + 'static,
    F: Future<Output = Result<Bytes, E>>,
{
    Ok(envelope::json_bytes(StatusCode::OK, get_or_build(cache, key, label, build).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn builds_once_and_keeps_failures_out() {
        let cache: Cache<u8, u32> = Cache::new(8);
        let first = get_or_build(&cache, 1, "t", async { Ok::<_, ApiError>(7) }).await.unwrap();
        let again = get_or_build(&cache, 1, "t", async { Ok::<_, ApiError>(9) }).await.unwrap();
        assert_eq!((first, again), (7, 7));

        let failed = get_or_build(&cache, 2, "t", async { Err::<u32, _>(anyhow::anyhow!("down")) }).await;
        assert!(matches!(failed, Err(ApiError::Internal(_))));
        let later = get_or_build(&cache, 2, "t", async { Ok::<_, ApiError>(3) }).await.unwrap();
        assert_eq!(later, 3);
    }

    #[tokio::test]
    async fn envelope_answers_200_json() {
        let cache: Cache<(), Bytes> = Cache::new(1);
        let res = envelope(&cache, (), "t", async { Ok::<_, ApiError>(Bytes::from_static(b"{}")) }).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()["content-type"], "application/json");
    }
}
