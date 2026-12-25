//! Remote image fetch: an event cover or banner given as an outside URL is
//! downloaded and stored under a key (Django `fetch_event_image_from_url`).
//!
//! Each hop resolves the host once, refuses it unless every address is a
//! public one ([`public_ip`]), and connects to the address it vetted: the
//! client is pinned to it, so the request makes no second lookup (W4-EVT-23).
//! The URL keeps its host name, so TLS still checks the certificate against
//! it. Redirects are followed by hand, at most five, each hop vetted again;
//! the body is cut off past the purpose's size; the bytes must be an image
//! the purpose takes. The texts are Django's.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use reqwest::Url;

use super::key::{Format, Purpose};

/// One hop's whole deadline (Django `FETCH_TIMEOUT`).
pub const TIMEOUT: Duration = Duration::from_secs(15);

/// Redirects followed (Django `MAX_REDIRECTS`).
pub const MAX_REDIRECTS: usize = 5;

/// The `User-Agent` of every fetch.
const AGENT: &str = "mulearn-rs-media/1.0";

/// Why a remote image was not fetched, in Django's words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// Not an `http(s)` URL with a host and no user name, or a host that does
    /// not resolve, or one with an address that is not public.
    #[error("URL is not allowed")]
    NotAllowed,
    /// The connection or the request failed (details are logged).
    #[error("Failed to download image: connection error")]
    Connection,
    /// The server answered something other than 200 or a redirect.
    #[error("Failed to download image (HTTP {0})")]
    Status(u16),
    /// A redirect without a `Location`.
    #[error("Redirect without Location header")]
    NoLocation,
    /// More than [`MAX_REDIRECTS`] redirects.
    #[error("Too many redirects")]
    TooManyRedirects,
    /// The body passed the purpose's size.
    #[error("Downloaded file exceeds 5MB limit")]
    TooLarge,
    /// A `Content-Type` that is not `image/...`.
    #[error("URL did not return an image")]
    NotImage,
    /// Bytes that are not an image the purpose takes.
    #[error("Invalid or corrupted image file")]
    Invalid,
}

/// A downloaded image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    /// What the bytes are.
    pub format: Format,
    /// The bytes.
    pub bytes: Bytes,
}

/// Where host names are looked up.
#[derive(Debug, Clone)]
pub enum Resolver {
    /// The system resolver.
    System,
    /// Fixed answers; any other name does not resolve. Tests use it to name
    /// a local server by a host name no DNS knows.
    Fixed(Vec<(String, IpAddr)>),
}

/// A remote image fetcher.
#[derive(Debug, Clone)]
pub struct Fetch {
    resolver: Resolver,
    allowed: fn(IpAddr) -> bool,
    timeout: Duration,
}

impl Fetch {
    /// The production fetcher: the system resolver, public addresses only.
    pub fn public() -> Self {
        Self::new(Resolver::System, public_ip)
    }

    /// A fetcher with its own resolver and address rule.
    pub fn new(resolver: Resolver, allowed: fn(IpAddr) -> bool) -> Self {
        Self { resolver, allowed, timeout: TIMEOUT }
    }

    /// Downloads the image at `url` for `purpose`.
    ///
    /// # Errors
    /// [`FetchError`], in Django's order: the URL, each hop, the status, the
    /// size, the type, the bytes.
    pub async fn image(&self, url: &str, purpose: Purpose) -> Result<Fetched, FetchError> {
        let mut current = Url::parse(url.trim()).map_err(|_| FetchError::NotAllowed)?;
        for _ in 0..=MAX_REDIRECTS {
            let resp = self.hop(&current).await?;
            let status = resp.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let loc = resp.headers().get(reqwest::header::LOCATION).and_then(|l| l.to_str().ok());
                let loc = loc.ok_or(FetchError::NoLocation)?;
                current = current.join(loc).map_err(|_| FetchError::NotAllowed)?;
                continue;
            }
            if status != 200 {
                return Err(FetchError::Status(status));
            }
            return read_image(resp, purpose).await;
        }
        Err(FetchError::TooManyRedirects)
    }

    /// One request to `url`, pinned to the address its host was vetted at.
    async fn hop(&self, url: &Url) -> Result<reqwest::Response, FetchError> {
        if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
            return Err(FetchError::NotAllowed);
        }
        let host = url.host_str().filter(|h| !h.is_empty()).ok_or(FetchError::NotAllowed)?;
        let port = url.port_or_known_default().ok_or(FetchError::NotAllowed)?;
        let literal = ip_literal(host);
        let addrs = match literal {
            Some(ip) => vec![ip],
            None => self.lookup(host, port).await,
        };
        if addrs.is_empty() || !addrs.iter().all(|ip| (self.allowed)(*ip)) {
            return Err(FetchError::NotAllowed);
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(self.timeout)
            .connect_timeout(Duration::from_secs(5));
        if literal.is_none() {
            builder = builder.resolve(host, SocketAddr::new(addrs[0], port));
        }
        let client = builder.build().map_err(|e| connection_error(&e))?;
        client
            .get(url.clone())
            .header(reqwest::header::USER_AGENT, AGENT)
            .send()
            .await
            .map_err(|e| connection_error(&e))
    }

    /// Every address `host` resolves to; none when it does not resolve.
    async fn lookup(&self, host: &str, port: u16) -> Vec<IpAddr> {
        match &self.resolver {
            Resolver::System => match tokio::net::lookup_host((host, port)).await {
                Ok(found) => found.map(|a| a.ip()).collect(),
                Err(_) => Vec::new(),
            },
            Resolver::Fixed(names) => names.iter().filter(|(n, _)| n == host).map(|(_, ip)| *ip).collect(),
        }
    }
}

fn connection_error(e: &reqwest::Error) -> FetchError {
    tracing::warn!(error = %e, "media fetch: connection error");
    FetchError::Connection
}

/// The address a URL's host names literally (`127.0.0.1`, `[::1]`).
fn ip_literal(host: &str) -> Option<IpAddr> {
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    bare.parse().ok()
}

/// The body, cut off past the purpose's image size, then its type and bytes.
async fn read_image(mut resp: reqwest::Response, purpose: Purpose) -> Result<Fetched, FetchError> {
    let max = purpose.max_bytes(Format::Png);
    let mut body = BytesMut::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| connection_error(&e))? {
        if body.len() + chunk.len() > max {
            return Err(FetchError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    let ctype = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|c| c.to_str().ok()).unwrap_or("");
    let ctype = ctype.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !ctype.is_empty() && !ctype.starts_with("image/") {
        return Err(FetchError::NotImage);
    }
    let format = Format::sniff(&body).filter(|f| *f != Format::Pdf && purpose.takes(*f)).ok_or(FetchError::Invalid)?;
    Ok(Fetched { format, bytes: body.freeze() })
}

/// Whether `ip` is a public unicast address. Refused IPv4: private, shared
/// (CGNAT), loopback, link-local, documentation, benchmarking, reserved,
/// multicast, broadcast and "this network" addresses. IPv6 passes only in
/// global unicast space (`2000::/3`) outside the special `2001::/23`, the
/// documentation `2001:db8::/32` and 6to4 `2002::/16`; so mapped and
/// translated IPv4, unique-local, link-local, site-local and multicast
/// addresses are refused (Python's `is_private`, `is_loopback`,
/// `is_link_local`, `is_reserved` and `is_multicast`, which Django checks).
///
/// ```
/// use platform::media::public_ip;
/// assert!(public_ip("93.184.216.34".parse().unwrap()));
/// assert!(public_ip("2606:4700::1111".parse().unwrap()));
/// assert!(!public_ip("169.254.169.254".parse().unwrap()));
/// assert!(!public_ip("::ffff:10.0.0.1".parse().unwrap()));
/// ```
pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    (s[0] & 0xe000) == 0x2000 && !(s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8)) && s[0] != 0x2002
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
