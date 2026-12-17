//! Discord sync messages, sent off the request path.
//!
//! Django posts `"{category}<|=|>{action}<|=|>{values...}"` to the bot's
//! webhook synchronously, up to three attempts with sleeps, inside the user's
//! request. Here a handler only enqueues the message (bounded queue); one
//! background task delivers it with the same retry rules and logs failures.
//! A full queue drops the message and counts it rather than slowing requests.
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

/// Handle used by request handlers to queue Discord sync messages.
#[derive(Clone, Debug)]
pub struct Webhooks {
    tx: Option<mpsc::Sender<(String, Span)>>,
}

impl Webhooks {
    /// Starts the delivery task, or a no-op handle when no webhook is configured.
    pub fn start(url: Option<Secret>, client: reqwest::Client) -> Self {
        let Some(url) = url else { return Self { tx: None } };
        let (tx, rx) = mpsc::channel(QUEUE);
        tokio::spawn(deliver(url, client, rx));
        Self { tx: Some(tx) }
    }

    /// A handle that drops everything (tests).
    pub fn disabled() -> Self {
        Self { tx: None }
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
}

async fn deliver(url: Secret, client: reqwest::Client, mut rx: mpsc::Receiver<(String, Span)>) {
    while let Some((text, span)) = rx.recv().await {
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
    async fn without_a_webhook_messages_are_dropped() {
        Webhooks::disabled().general_update("user", "update", &["z"]);
        let none = Webhooks::start(None, reqwest::Client::new());
        assert!(none.tx.is_none());
        none.general_update("user", "update", &["z"]);
    }
}
