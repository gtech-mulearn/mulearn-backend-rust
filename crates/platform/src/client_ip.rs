//! The caller's address, for rate limits (W1-B31).
//!
//! Each proxy in front of the API appends the address it received the
//! request from to `X-Forwarded-For`, so with N trusted proxies the client is
//! the N-th entry from the right. Behind nginx alone N is 1
//! (`MULEARN_RS_TRUSTED_PROXIES`). Entries further left are written by the
//! client and never trusted. This is the authserver's `client_ip` rule.
//!
//! Django's limits keyed on the first entry, or the whole header, so a caller
//! could pick a fresh key on every request and the stated limits never held.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::HeaderMap;
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::Response;

/// `X-Forwarded-For`.
pub const FORWARDED_FOR: &str = "x-forwarded-for";

/// The caller's address as the trusted proxies saw it. Extracting it never
/// fails: without the middleware, or without any address, it is `0.0.0.0`,
/// one shared bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientIp(pub IpAddr);

/// The client address from `X-Forwarded-For` entries and the socket peer.
///
/// ```
/// use std::net::IpAddr;
/// use platform::client_ip::client_ip;
/// let peer: IpAddr = "10.0.0.2".parse().unwrap();
/// // nginx appended the real client; the first entry is what the client sent.
/// assert_eq!(client_ip(&["6.6.6.6, 1.2.3.4"], Some(peer), 1), "1.2.3.4".parse::<IpAddr>().unwrap());
/// // Fewer entries than proxies: the peer.
/// assert_eq!(client_ip(&[], Some(peer), 1), peer);
/// // No proxies trusted: the header is ignored.
/// assert_eq!(client_ip(&["1.2.3.4"], Some(peer), 0), peer);
/// ```
pub fn client_ip(forwarded_for: &[&str], peer: Option<IpAddr>, trusted_proxies: usize) -> IpAddr {
    let entries: Vec<&str> =
        forwarded_for.iter().flat_map(|line| line.split(',')).map(str::trim).filter(|e| !e.is_empty()).collect();
    let fallback = peer.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    if trusted_proxies == 0 || entries.len() < trusted_proxies {
        return fallback;
    }
    parse(entries[entries.len() - trusted_proxies]).unwrap_or(fallback)
}

/// An address, with or without a port (`1.2.3.4`, `1.2.3.4:80`, `[::1]:80`).
fn parse(entry: &str) -> Option<IpAddr> {
    entry.parse::<IpAddr>().ok().or_else(|| entry.parse::<SocketAddr>().ok().map(|s| s.ip()))
}

fn forwarded_lines(headers: &HeaderMap) -> Vec<&str> {
    headers.get_all(FORWARDED_FOR).iter().filter_map(|v| v.to_str().ok()).collect()
}

/// Puts [`ClientIp`] on every request. State: the number of trusted proxies.
pub async fn middleware(State(trusted_proxies): State<usize>, mut req: Request, next: Next) -> Response {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let ip = client_ip(&forwarded_lines(req.headers()), peer, trusted_proxies);
    req.extensions_mut().insert(ClientIp(ip));
    next.run(req).await
}

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(parts: &mut Parts, _: &S) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Ok(parts
            .extensions
            .get::<Self>()
            .copied()
            .unwrap_or(Self(IpAddr::V4(Ipv4Addr::UNSPECIFIED)))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn nth_entry_from_the_right() {
        let peer = Some(ip("10.0.0.9"));
        assert_eq!(client_ip(&["9.9.9.9, 1.1.1.1, 2.2.2.2"], peer, 2), ip("1.1.1.1"));
        assert_eq!(client_ip(&["9.9.9.9", "1.1.1.1"], peer, 1), ip("1.1.1.1"), "header lines are joined");
        assert_eq!(client_ip(&[" , 3.3.3.3 ,"], peer, 1), ip("3.3.3.3"), "empty entries are skipped");
        assert_eq!(client_ip(&["[2001:db8::1]:443"], peer, 1), ip("2001:db8::1"));
        assert_eq!(client_ip(&["1.2.3.4:5678"], peer, 1), ip("1.2.3.4"));
        assert_eq!(client_ip(&["not-an-ip"], peer, 1), ip("10.0.0.9"), "garbage falls back to the peer");
        assert_eq!(client_ip(&["1.1.1.1"], None, 2), ip("0.0.0.0"), "no peer, too few entries");
    }

    /// The middleware over a real socket: the peer address without a header,
    /// the trusted entry with one, and a throttle keyed on it.
    #[tokio::test]
    async fn middleware_reads_the_peer_and_the_trusted_entry() {
        use axum::Router;
        use axum::response::IntoResponse;
        use axum::routing::get;

        use crate::throttle::{Limiter, Rate};

        let limiter = Limiter::new("test", Rate::per_minute(2));
        let app = Router::new()
            .route(
                "/ip",
                get(move |ClientIp(ip): ClientIp| {
                    let limiter = limiter.clone();
                    async move {
                        match limiter.check(&ip.to_string()) {
                            Ok(()) => ip.to_string().into_response(),
                            Err(e) => e.into_response(),
                        }
                    }
                }),
            )
            .layer(axum::middleware::from_fn_with_state(1usize, middleware));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/ip", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap();
        });
        let client = reqwest::Client::new();
        let get = |xff: Option<&'static str>| {
            let mut req = client.get(&url);
            if let Some(v) = xff {
                req = req.header(FORWARDED_FOR, v);
            }
            async move { req.send().await.unwrap() }
        };

        assert_eq!(get(None).await.text().await.unwrap(), "127.0.0.1");
        assert_eq!(get(Some("6.6.6.6, 1.2.3.4")).await.text().await.unwrap(), "1.2.3.4");
        assert_eq!(get(Some("7.7.7.7, 1.2.3.4")).await.text().await.unwrap(), "1.2.3.4");
        // A third request from 1.2.3.4 is refused whatever it puts on the left.
        let refused = get(Some("8.8.8.8, 1.2.3.4")).await;
        assert_eq!(refused.status(), 429);
        assert_eq!(refused.headers()["retry-after"], "30");
        let body: serde_json::Value = refused.json().await.unwrap();
        assert_eq!(body["message"]["general"][0], "Request was throttled. Expected available in 30 seconds.");
        assert_eq!(get(Some("1.2.3.5")).await.status(), 200, "another client has its own bucket");
    }

    proptest! {
        /// Whatever the client writes to the left of the trusted entries never
        /// changes the answer.
        #[test]
        fn client_written_entries_are_ignored(spoofed in proptest::collection::vec("[ -~]{0,20}", 0..5), last in any::<u32>()) {
            let real = IpAddr::from(last.to_be_bytes());
            let mut parts: Vec<String> = spoofed.iter().map(|s| s.replace(',', "")).collect();
            parts.push(real.to_string());
            let header = parts.join(",");
            prop_assert_eq!(client_ip(&[header.as_str()], Some(ip("10.0.0.1")), 1), real);
        }
    }
}
