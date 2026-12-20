//! Which links an announcement may carry (W2-NTF-24, owner decision,
//! revised 2026-12-20: any host, so an announcement can point outside).
//!
//! Django stored any text as an announcement's link, `javascript:` and
//! `data:` URLs included. The dashboard and the app open only `https://`
//! links and app paths, so anything else could never open for a user.
//! Here a link is an `https://` URL on any host, or an app path starting
//! with one `/`; anything else is refused when it is written.

/// The field error for any other link.
pub const LINK_REFUSED: &str = "Enter an https:// link or an app path starting with /.";

/// True for a link an announcement may carry.
///
/// ```
/// use notify::links::link_ok;
/// assert!(link_ok("https://mulearn.org/events?id=1"));
/// assert!(link_ok("HTTPS://forms.example.com/apply"));
/// assert!(link_ok("/dashboard/events"));
/// assert!(!link_ok("http://example.com"));
/// assert!(!link_ok("https://"));
/// assert!(!link_ok("https:///path"));
/// assert!(!link_ok("//example.com"));
/// assert!(!link_ok("/\\example.com"));
/// assert!(!link_ok("javascript:alert(1)"));
/// assert!(!link_ok("data:text/html,hi"));
/// assert!(!link_ok("/a b"));
/// ```
pub fn link_ok(link: &str) -> bool {
    if link.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if let Some(path) = link.strip_prefix('/') {
        // `//host` and `/\host` leave the app in a browser: write the https link.
        return !path.starts_with(['/', '\\']);
    }
    let Some(scheme) = link.get(..8) else { return false };
    let host = link[8..].split(['/', '?', '#', '\\']).next().unwrap_or("");
    scheme.eq_ignore_ascii_case("https://") && !host.is_empty()
}
