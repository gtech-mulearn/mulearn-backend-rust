//! The fetch against a local fake server: one accept loop that answers each
//! request from a fixed script, and counts the connections it saw.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::media::MAX_IMAGE;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000";

/// One canned answer: status, extra headers, body.
type Answer = (u16, Vec<(&'static str, String)>, Vec<u8>);

/// A fake server on 127.0.0.1 answering by request path.
struct Fake {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
}

impl Fake {
    async fn start(answer: fn(&str, SocketAddr) -> Answer) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                seen.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let (status, headers, body) = answer(&path, addr);
                    let mut out =
                        format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
                    for (k, v) in headers {
                        out.push_str(k);
                        out.push_str(": ");
                        out.push_str(&v);
                        out.push_str("\r\n");
                    }
                    out.push_str("\r\n");
                    let _ = sock.write_all(out.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                });
            }
        });
        Self { addr, hits }
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    /// A URL naming the fake by a host no DNS knows.
    fn url(&self, path: &str) -> String {
        format!("http://fake.test:{}{path}", self.addr.port())
    }
}

/// Fetches through `fake.test` pinned to the fake, loopback allowed.
fn local() -> Fetch {
    Fetch::new(Resolver::Fixed(vec![("fake.test".into(), IpAddr::V4(Ipv4Addr::LOCALHOST))]), |_| true)
}

fn png(path: &str, _: SocketAddr) -> Answer {
    match path {
        "/img.png" => (200, vec![("Content-Type", "image/png".into())], PNG.to_vec()),
        "/untyped" => (200, vec![], PNG.to_vec()),
        "/html" => (200, vec![("Content-Type", "text/html".into())], PNG.to_vec()),
        "/svg" => (200, vec![("Content-Type", "image/svg+xml".into())], b"<svg/>".to_vec()),
        "/pdf" => (200, vec![("Content-Type", "image/png".into())], b"%PDF-1.4".to_vec()),
        "/big" => (200, vec![("Content-Type", "image/png".into())], [PNG, &vec![0; MAX_IMAGE]].concat()),
        "/exact" => (200, vec![], [PNG, &vec![0; MAX_IMAGE - PNG.len()]].concat()),
        "/hop" => (302, vec![("Location", "/img.png".into())], vec![]),
        "/loop" => (302, vec![("Location", "/loop".into())], vec![]),
        "/bare" => (301, vec![], vec![]),
        "/metadata" => (307, vec![("Location", "http://169.254.169.254/latest".into())], vec![]),
        _ => (404, vec![], vec![]),
    }
}

#[tokio::test]
async fn a_pinned_host_downloads_the_image() {
    let fake = Fake::start(png).await;
    let got = local().image(&fake.url("/img.png"), Purpose::EventCover).await.unwrap();
    assert_eq!((got.format, &got.bytes[..]), (Format::Png, PNG));
    let got = local().image(&fake.url("/untyped"), Purpose::EventCover).await.unwrap();
    assert_eq!(got.format, Format::Png, "no Content-Type: the bytes decide");
    let got = local().image(&fake.url("/exact"), Purpose::EventCover).await.unwrap();
    assert_eq!(got.bytes.len(), MAX_IMAGE, "exactly the limit is kept");
}

#[tokio::test]
async fn the_production_rule_refuses_loopback_without_connecting() {
    let fake = Fake::start(png).await;
    let url = format!("http://127.0.0.1:{}/img.png", fake.addr.port());
    assert_eq!(Fetch::public().image(&url, Purpose::EventCover).await, Err(FetchError::NotAllowed));
    let pinned = Fetch::new(Resolver::Fixed(vec![("fake.test".into(), IpAddr::V4(Ipv4Addr::LOCALHOST))]), public_ip);
    assert_eq!(pinned.image(&fake.url("/img.png"), Purpose::EventCover).await, Err(FetchError::NotAllowed));
    assert_eq!(fake.hits(), 0, "a refused address is never connected to");
}

#[tokio::test]
async fn one_refused_address_refuses_the_host() {
    let fake = Fake::start(png).await;
    let both = vec![
        ("fake.test".into(), IpAddr::V4(Ipv4Addr::LOCALHOST)),
        ("fake.test".into(), IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))),
    ];
    let f = Fetch::new(Resolver::Fixed(both), |ip| ip.is_loopback());
    assert_eq!(f.image(&fake.url("/img.png"), Purpose::EventCover).await, Err(FetchError::NotAllowed));
    assert_eq!(fake.hits(), 0, "every address the name has must pass");
}

#[tokio::test]
async fn names_that_do_not_resolve_and_bad_urls_are_refused() {
    let fake = Fake::start(png).await;
    let f = local();
    let other = format!("http://other.test:{}/img.png", fake.addr.port());
    for url in [other.as_str(), "ftp://fake.test/x", "http://u:p@fake.test/x", "not a url", ""] {
        assert_eq!(f.image(url, Purpose::EventCover).await, Err(FetchError::NotAllowed), "{url}");
    }
    let user_only = format!("http://u@fake.test:{}/img.png", fake.addr.port());
    assert_eq!(f.image(&user_only, Purpose::EventCover).await, Err(FetchError::NotAllowed));
    assert_eq!(fake.hits(), 0);
}

#[tokio::test]
async fn redirects_are_vetted_hop_by_hop() {
    let fake = Fake::start(png).await;
    let f = local();
    assert_eq!(f.image(&fake.url("/hop"), Purpose::EventCover).await.unwrap().format, Format::Png);
    assert_eq!(fake.hits(), 2);
    let strict = Fetch::new(Resolver::Fixed(vec![("fake.test".into(), IpAddr::V4(Ipv4Addr::LOCALHOST))]), |ip| {
        ip != IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))
    });
    assert_eq!(strict.image(&fake.url("/metadata"), Purpose::EventCover).await, Err(FetchError::NotAllowed));
    assert_eq!(fake.hits(), 3, "the metadata hop was refused before any connection");
    assert_eq!(f.image(&fake.url("/loop"), Purpose::EventCover).await, Err(FetchError::TooManyRedirects));
    assert_eq!(fake.hits(), 3 + MAX_REDIRECTS + 1, "the first request and five redirects");
    assert_eq!(f.image(&fake.url("/bare"), Purpose::EventCover).await, Err(FetchError::NoLocation));
}

#[tokio::test]
async fn bad_answers_are_named() {
    let fake = Fake::start(png).await;
    let f = local();
    let cover = Purpose::EventCover;
    assert_eq!(f.image(&fake.url("/gone"), cover).await, Err(FetchError::Status(404)));
    assert_eq!(f.image(&fake.url("/big"), cover).await, Err(FetchError::TooLarge));
    assert_eq!(f.image(&fake.url("/html"), cover).await, Err(FetchError::NotImage));
    assert_eq!(f.image(&fake.url("/svg"), cover).await, Err(FetchError::Invalid));
    assert_eq!(
        f.image(&fake.url("/pdf"), Purpose::ComicPage).await,
        Err(FetchError::Invalid),
        "a fetch is images only"
    );
}

#[tokio::test]
async fn a_closed_port_is_a_connection_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let url = format!("http://fake.test:{port}/x");
    assert_eq!(local().image(&url, Purpose::EventCover).await, Err(FetchError::Connection));
}

#[test]
fn errors_read_as_django_wrote_them() {
    assert_eq!(FetchError::NotAllowed.to_string(), "URL is not allowed");
    assert_eq!(FetchError::Status(403).to_string(), "Failed to download image (HTTP 403)");
    assert_eq!(FetchError::TooLarge.to_string(), "Downloaded file exceeds 5MB limit");
    assert_eq!(FetchError::Connection.to_string(), "Failed to download image: connection error");
}

#[test]
fn only_public_addresses_pass() {
    let refused = [
        "0.0.0.0",
        "0.1.2.3",
        "10.0.0.1",
        "127.0.0.1",
        "100.64.0.1",
        "100.127.255.255",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.255",
        "192.0.0.8",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.1.1",
        "198.18.0.1",
        "198.19.255.255",
        "198.51.100.7",
        "203.0.113.9",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "ff02::1",
        "fe80::1",
        "fec0::1",
        "fc00::1",
        "fd12::1",
        "2001:db8::1",
        "2001:10::1",
        "2001:1ff::1",
        "2002:a00:1::1",
        "::ffff:127.0.0.1",
        "::ffff:8.8.8.8",
        "::127.0.0.1",
        "64:ff9b::808:808",
        "100::1",
        "4000::1",
        "1fff::1",
    ];
    for ip in refused {
        assert!(!public_ip(ip.parse().unwrap()), "{ip}");
    }
    let allowed = [
        "1.1.1.1",
        "8.8.8.8",
        "100.63.255.255",
        "100.128.0.1",
        "172.15.0.1",
        "172.32.0.1",
        "192.0.1.1",
        "192.169.0.1",
        "198.17.0.1",
        "198.20.0.1",
        "223.255.255.255",
        "2606:4700::1111",
        "2001:4860::8888",
        "2001:200::1",
        "2003::1",
        "3fff::1",
    ];
    for ip in allowed {
        assert!(public_ip(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn ip_literals_are_read_with_or_without_brackets() {
    assert_eq!(ip_literal("127.0.0.1"), Some(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    assert_eq!(ip_literal("[::1]"), Some("::1".parse().unwrap()));
    assert_eq!(ip_literal("fake.test"), None);
}
