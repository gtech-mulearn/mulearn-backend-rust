//! Discord sync messages, sent off the request path.
//!
//! Django posts `"{category}<|=|>{action}<|=|>{values...}"` to the bot's
//! webhook synchronously, up to three attempts with sleeps, inside the user's
//! request. Here a handler only enqueues the message (bounded queue); one
//! background task delivers it with the same retry rules and logs failures.
//! A full queue drops the message and counts it rather than slowing requests.
//! A bulk job (an import of thousands of rows) queues with
//! [`Webhooks::queue_all`] instead: a background task feeds a second queue,
//! waiting for room, so none of its messages is dropped, and the delivery
//! task serves request messages first, so the job never crowds them out.
//! Each message is delivered inside the tracing span of the request that
//! queued it, so a failure is logged with that request's id.
//! A transactional outbox is the next step for guaranteed delivery.

use std::time::Duration;

use tokio::sync::mpsc;
use tracing::{Instrument as _, Span};

use crate::config::Secret;

const ATTEMPTS: u32 = 3;
const MAX_WAIT: Duration = Duration::from_secs(5);
const QUEUE: usize = 4096;
/// Room in the bulk queue; [`Webhooks::queue_all`] waits past it.
const BULK_QUEUE: usize = 256;

/// Builds the bot's message text.
///
/// ```
/// assert_eq!(platform::webhook::content("user", "update", &["u-1"]), "user<|=|>update<|=|>u-1");
/// ```
pub fn content(category: &str, action: &str, values: &[&str]) -> String {
    let mut text = format!("{category}<|=|>{action}");
    for v in values {
        text.push_str("<|=|>");
        text.push_str(v);
    }
    text
}

/// Django's `BULK_ROLE_CHUNK`: user ids per `bulk-role` message (one
/// message for every user passed Discord's 2,000 characters past ~53).
pub const BULK_ROLE_CHUNK: usize = 40;

/// The id lists of Django's `bulk_role_updates`: at most
/// [`BULK_ROLE_CHUNK`] comma-joined ids each, empty ids left out.
///
/// ```
/// use platform::webhook::bulk_role_chunks;
/// let ids: Vec<String> = (0..85).map(|i| format!("u{i}")).collect();
/// let chunks = bulk_role_chunks(&ids);
/// assert_eq!(chunks.len(), 3);
/// assert!(chunks[0].starts_with("u0,u1,") && chunks[0].ends_with(",u39"));
/// assert_eq!(chunks[2], "u80,u81,u82,u83,u84");
/// assert_eq!(bulk_role_chunks(&["a", "", "b"]), ["a,b"]);
/// assert!(bulk_role_chunks::<&str>(&[]).is_empty());
/// ```
pub fn bulk_role_chunks<S: AsRef<str>>(ids: &[S]) -> Vec<String> {
    let ids: Vec<&str> = ids.iter().map(AsRef::as_ref).filter(|id| !id.is_empty()).collect();
    ids.chunks(BULK_ROLE_CHUNK).map(|chunk| chunk.join(",")).collect()
}

/// Handle used by request handlers to queue Discord sync messages.
#[derive(Clone, Debug)]
pub struct Webhooks {
    tx: Option<mpsc::Sender<(String, Span)>>,
    bulk: Option<mpsc::Sender<(String, Span)>>,
}

impl Webhooks {
    /// Starts the delivery task, or a no-op handle when no webhook is configured.
    pub fn start(url: Option<Secret>, client: reqwest::Client) -> Self {
        let Some(url) = url else { return Self::disabled() };
        let (tx, rx) = mpsc::channel(QUEUE);
        let (bulk, bulk_rx) = mpsc::channel(BULK_QUEUE);
        tokio::spawn(deliver(url, client, rx, bulk_rx));
        Self { tx: Some(tx), bulk: Some(bulk) }
    }

    /// A handle that drops everything (tests).
    pub fn disabled() -> Self {
        Self { tx: None, bulk: None }
    }

    /// Queues `category<|=|>action<|=|>values...`.
    pub fn general_update(&self, category: &str, action: &str, values: &[&str]) {
        let Some(tx) = &self.tx else {
            metrics::counter!("mulearn_webhook_skipped_total").increment(1);
            return;
        };
        if tx.try_send((content(category, action, values), Span::current())).is_err() {
            metrics::counter!("mulearn_webhook_dropped_total").increment(1);
            tracing::error!(category, action, "discord sync queue full; message dropped");
        }
    }

    /// Queues every message of a bulk job (texts built by [`content`]),
    /// dropping none: a background task feeds them to the bulk queue,
    /// waiting for room, and the caller returns at once.
    pub fn queue_all(&self, texts: Vec<String>) {
        if texts.is_empty() {
            return;
        }
        let Some(bulk) = self.bulk.clone() else {
            metrics::counter!("mulearn_webhook_skipped_total").increment(texts.len() as u64);
            return;
        };
        let span = Span::current();
        let feed = async move {
            for text in texts {
                if bulk.send((text, Span::current())).await.is_err() {
                    tracing::error!("discord sync stopped; bulk messages dropped");
                    metrics::counter!("mulearn_webhook_dropped_total").increment(1);
                    return;
                }
            }
        };
        tokio::spawn(feed.instrument(span));
    }

    /// Django's `bulk_role_updates`: `bulk-role<|=|>action<|=|>title<|=|>ids`
    /// for each chunk of [`bulk_role_chunks`]; nothing for no ids.
    pub fn bulk_role<S: AsRef<str>>(&self, action: &str, title: &str, user_ids: &[S]) {
        for chunk in bulk_role_chunks(user_ids) {
            self.general_update("bulk-role", action, &[title, &chunk]);
        }
    }
}

/// Delivers request messages first, then bulk ones, until both queues close.
async fn deliver(
    url: Secret,
    client: reqwest::Client,
    mut rx: mpsc::Receiver<(String, Span)>,
    mut bulk: mpsc::Receiver<(String, Span)>,
) {
    loop {
        let (text, span) = tokio::select! {
            biased;
            Some(next) = rx.recv() => next,
            Some(next) = bulk.recv() => next,
            else => break,
        };
        send(&url, &client, &text).instrument(span).await;
    }
}

/// One message, up to [`ATTEMPTS`] tries.
async fn send(url: &Secret, client: &reqwest::Client, text: &str) {
    let mut attempt = 1;
    loop {
        let sent = client
            .post(url.expose())
            .timeout(Duration::from_secs(8))
            .json(&serde_json::json!({ "content": text }))
            .send()
            .await;
        match sent {
            Ok(r) if r.status().is_success() => {
                metrics::counter!("mulearn_webhook_sent_total").increment(1);
                break;
            }
            Ok(r) if r.status().as_u16() == 429 && attempt < ATTEMPTS => {
                let wait = r
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<f64>().ok())
                    .map_or(Duration::from_secs(1), Duration::from_secs_f64);
                tokio::time::sleep(wait.min(MAX_WAIT)).await;
                attempt += 1;
            }
            Ok(r) => {
                tracing::error!(status = r.status().as_u16(), "discord sync rejected");
                metrics::counter!("mulearn_webhook_failed_total").increment(1);
                break;
            }
            Err(err) => {
                tracing::error!(error = %err, "discord sync failed to send");
                metrics::counter!("mulearn_webhook_failed_total").increment(1);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    use axum::Router;
    use axum::http::StatusCode;
    use axum::routing::post;

    use super::*;

    /// A webhook that always answers `status`, counting calls.
    async fn bot(status: StatusCode) -> (Secret, Arc<AtomicUsize>) {
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let app = Router::new().route(
            "/",
            post(move || {
                let counter = Arc::clone(&counter);
                async move {
                    counter.fetch_add(1, SeqCst);
                    status
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (Secret::new(url), hits)
    }

    /// A webhook that answers 200 and records each message's text, in order.
    async fn recorder() -> (Secret, Arc<std::sync::Mutex<Vec<String>>>) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let app = Router::new().route(
            "/",
            post(move |axum::Json(body): axum::Json<serde_json::Value>| {
                let log = Arc::clone(&log);
                async move {
                    log.lock().unwrap().push(body["content"].as_str().unwrap_or_default().to_owned());
                    StatusCode::OK
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (Secret::new(url), seen)
    }

    async fn wait_for(hits: &AtomicUsize, n: usize) {
        for _ in 0..500 {
            if hits.load(SeqCst) >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("expected {n} deliveries, saw {}", hits.load(SeqCst));
    }

    #[tokio::test]
    async fn a_rejected_message_is_not_retried_and_the_queue_moves_on() {
        let (url, hits) = bot(StatusCode::INTERNAL_SERVER_ERROR).await;
        let hooks = Webhooks::start(Some(url), reqwest::Client::new());
        hooks.general_update("user", "update", &["a"]);
        hooks.general_update("user", "update", &["b"]);
        wait_for(&hits, 2).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(hits.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn throttling_is_retried_three_times_at_most() {
        let (url, hits) = bot(StatusCode::TOO_MANY_REQUESTS).await;
        let hooks = Webhooks::start(Some(url), reqwest::Client::new());
        hooks.general_update("karma-info", "update", &["log"]);
        wait_for(&hits, 3).await;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(hits.load(SeqCst), 3, "no fourth attempt");
    }

    #[tokio::test]
    async fn an_unreachable_bot_is_logged_and_the_queue_stays_open() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dead = Webhooks::start(Some(Secret::new(format!("http://127.0.0.1:{port}/"))), reqwest::Client::new());
        dead.general_update("user", "update", &["x"]);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let tx = dead.tx.as_ref().unwrap();
        assert!(!tx.is_closed(), "the delivery task survived the send error");
        assert_eq!(tx.capacity(), QUEUE, "and took the message off the queue");
    }

    #[tokio::test]
    async fn bulk_role_sends_one_message_per_chunk() {
        let (url, hits) = bot(StatusCode::OK).await;
        let hooks = Webhooks::start(Some(url), reqwest::Client::new());
        let ids: Vec<String> = (0..41).map(|i| i.to_string()).collect();
        hooks.bulk_role("delete", "Intern", &ids);
        wait_for(&hits, 2).await;
        hooks.bulk_role::<&str>("delete", "Intern", &[]);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(hits.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn without_a_webhook_messages_are_dropped() {
        Webhooks::disabled().general_update("user", "update", &["z"]);
        let none = Webhooks::start(None, reqwest::Client::new());
        assert!(none.tx.is_none() && none.bulk.is_none());
        none.general_update("user", "update", &["z"]);
        none.queue_all(vec![content("user", "update", &["z"])]);
    }

    #[tokio::test]
    async fn a_bulk_job_past_the_queue_loses_nothing_and_requests_go_first() {
        let (url, seen) = recorder().await;
        let hooks = Webhooks::start(Some(url), reqwest::Client::new());
        let n = BULK_QUEUE * 3;
        let texts: Vec<String> = (0..n).map(|i| content("community", "create", &[&i.to_string()])).collect();
        hooks.queue_all(texts.clone());
        hooks.queue_all(Vec::new());
        let requests: Vec<String> = (0..20).map(|i| content("user", "update", &[&format!("now{i}")])).collect();
        for i in 0..20 {
            hooks.general_update("user", "update", &[&format!("now{i}")]);
        }
        for _ in 0..1000 {
            if seen.lock().unwrap().len() >= n + requests.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let got = seen.lock().unwrap().clone();
        assert_eq!(got.len(), n + requests.len(), "every message, none twice");
        assert_eq!(got[..requests.len()], requests[..], "request messages go before the queued job");
        assert_eq!(got[requests.len()..], texts[..], "and the job's in order");
    }
}
