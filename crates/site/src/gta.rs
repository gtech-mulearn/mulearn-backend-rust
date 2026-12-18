//! `GET public/gta-sandshore/` (`common_views.py::GTASANDSHOREAPI`): college
//! submission counts for one event, fetched from an outside site
//! (`MULEARN_RS_GTA_RANK_URL`) as `{college: count}`. Names lose their
//! spaces and are lowercased; names that become equal are added together,
//! in the order they first appear. Counts are read as Python's `int()`.
//!
//! Django called the site and rewrote a file on every request, and answered
//! 500 when the file was missing (W1-B19). Here ([ADR 0027]):
//! - a good answer is kept for 5 minutes, fetched once however many
//!   requests arrive together;
//! - when the site fails (or sends something that is not such a map), the
//!   last good answer is served and the site is tried again a minute later;
//! - with no good answer since start-up, the 500 envelope, for a minute.
//!
//! [ADR 0027]: ../../../docs/adr/0027-four-little-used-public-routes-kept.md

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use moka::Expiry;
use moka::future::Cache;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::py_int;
use serde_json::{Map, Value};

use crate::SiteState;

/// How long a good answer is kept.
pub const FRESH: Duration = Duration::from_mins(5);
/// How long a failure (served from the last good answer, or not) is kept.
pub const RETRY: Duration = Duration::from_mins(1);

#[derive(Clone)]
enum Entry {
    Fresh(Bytes),
    Stale(Bytes),
    Failed,
}

struct Ttl {
    fresh: Duration,
    retry: Duration,
}

impl Expiry<(), Entry> for Ttl {
    fn expire_after_create(&self, &(): &(), value: &Entry, _: Instant) -> Option<Duration> {
        Some(if matches!(value, Entry::Fresh(_)) { self.fresh } else { self.retry })
    }
}

/// The fetched counts, with the last good answer.
#[derive(Clone)]
pub struct Feed {
    url: Arc<str>,
    http: reqwest::Client,
    cache: Cache<(), Entry>,
    last_good: Arc<Mutex<Option<Bytes>>>,
}

impl Feed {
    /// A feed of `url` that keeps a good answer for `fresh` and a failure for `retry`.
    pub fn new(url: &str, http: reqwest::Client, fresh: Duration, retry: Duration) -> Self {
        Self {
            url: url.into(),
            http,
            cache: Cache::builder().max_capacity(1).expire_after(Ttl { fresh, retry }).build(),
            last_good: Arc::default(),
        }
    }

    /// The envelope to serve, or `None` when there has never been a good answer.
    pub async fn get(&self) -> Option<Bytes> {
        match self.cache.get_with((), self.load()).await {
            Entry::Fresh(b) | Entry::Stale(b) => Some(b),
            Entry::Failed => None,
        }
    }

    async fn load(&self) -> Entry {
        match self.fetch().await {
            Ok(bytes) => {
                *self.last_good.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(bytes.clone());
                Entry::Fresh(bytes)
            }
            Err(e) => {
                tracing::warn!(error = %e, "gta-sandshore: fetch failed, serving the last good answer");
                let last = self.last_good.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                last.map_or(Entry::Failed, Entry::Stale)
            }
        }
    }

    async fn fetch(&self) -> anyhow::Result<Bytes> {
        let res = self.http.get(&*self.url).timeout(Duration::from_secs(10)).send().await?;
        anyhow::ensure!(res.status() == reqwest::StatusCode::OK, "status {}", res.status());
        let body: Value = res.json().await?;
        let grouped = group(&body).ok_or_else(|| anyhow::anyhow!("not a map of counts"))?;
        Ok(envelope::success_bytes(&grouped)?)
    }
}

/// Python's `int(value)` for a JSON value.
fn count(v: &Value) -> Option<i64> {
    match v {
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Number(n) => n.as_i64().or_else(|| {
            let f = n.as_f64()?;
            // `int(float)` truncates; out-of-range floats would need big ints.
            (f.is_finite() && f.abs() < 9.2e18).then(|| f.trunc() as i64)
        }),
        Value::String(s) => py_int(s).and_then(|n| i64::try_from(n).ok()),
        _ => None,
    }
}

/// Django's grouping: spaces removed, lowercased, counts added up.
///
/// ```
/// use serde_json::json;
/// let g = site::gta::group(&json!({"CET Trivandrum": 2, "cettrivandrum": "3", "MEC": 1.9})).unwrap();
/// assert_eq!(serde_json::Value::Object(g), json!({"cettrivandrum": 5, "mec": 1}));
/// assert!(site::gta::group(&json!([1])).is_none());
/// assert!(site::gta::group(&json!({"a": "x"})).is_none());
/// ```
pub fn group(body: &Value) -> Option<Map<String, Value>> {
    let mut sums: Map<String, Value> = Map::new();
    for (college, n) in body.as_object()? {
        let key = college.replace(' ', "").to_lowercase();
        let n = count(n)?;
        let total = sums.get(&key).and_then(Value::as_i64).unwrap_or(0).checked_add(n)?;
        sums.insert(key, Value::from(total));
    }
    Some(sums)
}

/// `GET public/gta-sandshore/`.
pub async fn sandshore(State(st): State<SiteState>) -> ApiResult<Response> {
    match st.gta.get().await {
        Some(bytes) => Ok(envelope::json_bytes(StatusCode::OK, bytes)),
        None => Err(ApiError::internal(anyhow::anyhow!("gta-sandshore: no good answer since start-up"))),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Router;
    use axum::routing::get;
    use serde_json::json;

    use super::*;

    /// A fake site whose answers follow `script`, one per call (the last repeats).
    async fn fake(script: Vec<(u16, &'static str)>) -> (String, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let app = Router::new().route(
            "/rank",
            get(move || {
                let i = c.fetch_add(1, Ordering::SeqCst).min(script.len() - 1);
                let (status, body) = script[i];
                async move { (axum::http::StatusCode::from_u16(status).unwrap(), body) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/rank", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, calls)
    }

    fn response(b: &Bytes) -> Value {
        serde_json::from_slice::<Value>(b).unwrap()["response"].clone()
    }

    #[tokio::test]
    async fn fresh_then_last_good_then_recovered() {
        let (url, calls) = fake(vec![(200, r#"{"A B": 1, "ab": 2}"#), (500, "down"), (200, r#"{"C": 7}"#)]).await;
        let feed = Feed::new(&url, reqwest::Client::new(), Duration::from_millis(200), Duration::from_millis(200));
        let first = feed.get().await.unwrap();
        assert_eq!(response(&first), json!({"ab": 3}));
        // Many requests at once while fresh: no new call.
        let all = at_once(&feed).await;
        assert!(all.iter().all(|b| b == &first));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(feed.get().await.unwrap(), first, "the site failed: the last good answer");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(response(&feed.get().await.unwrap()), json!({"c": 7}));
    }

    async fn at_once(feed: &Feed) -> Vec<Bytes> {
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let f = feed.clone();
                tokio::spawn(async move { f.get().await })
            })
            .collect();
        let mut out = Vec::new();
        for t in tasks {
            out.push(t.await.unwrap().unwrap());
        }
        out
    }

    #[tokio::test]
    async fn the_first_fetch_is_shared() {
        let (url, calls) = fake(vec![(200, r#"{"a": 1}"#)]).await;
        let feed = Feed::new(&url, reqwest::Client::new(), FRESH, RETRY);
        assert_eq!(at_once(&feed).await.len(), 8);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "eight requests, one fetch");
    }

    #[tokio::test]
    async fn never_good_is_none_until_the_site_answers() {
        let (url, calls) = fake(vec![(200, "[1, 2]"), (200, r#"{"x": 1}"#)]).await;
        let feed = Feed::new(&url, reqwest::Client::new(), Duration::from_millis(200), Duration::from_millis(100));
        assert!(feed.get().await.is_none(), "not a map: no answer yet");
        assert!(feed.get().await.is_none(), "the failure is kept for the retry period");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(response(&feed.get().await.unwrap()), json!({"x": 1}));
    }
}
