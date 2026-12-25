//! Django's `validate_safe_url` (`utils/validators.py`): a link shown to
//! other users, https only, with a public domain name. Problem statement
//! submissions use it, and project links too (W4-PRJ-13).
//!
//! The URL is split as Python's `urlparse` splits it (netloc, user info,
//! host, port) and the host is checked in its IDNA form ([`idna`]). It is
//! not an SSRF guard: the server never fetches these links.

mod idna;

use std::net::IpAddr;

use platform::py::is_space;
use unicode_normalization::UnicodeNormalization;

/// The example a submission's messages name.
pub const SUBMISSION_EXAMPLE: &str = "https://github.com/you/project";

/// Longest link accepted, in characters.
pub const MAX_LEN: usize = 500;

/// The trimmed link when it is a safe https link of at most `max_len`
/// characters, else the message Django's validator raises. `example` is
/// the sample link the messages show.
///
/// ```
/// use projects::safe_url::{SUBMISSION_EXAMPLE, validate_safe_url};
/// let check = |v: &str| validate_safe_url(v, 500, SUBMISSION_EXAMPLE);
/// assert_eq!(check("  https://GitHub.com/a  ").as_deref(), Ok("https://GitHub.com/a"));
/// assert_eq!(check("https://münchen.de/x").as_deref(), Ok("https://münchen.de/x"));
/// assert_eq!(
///     check("http://github.com/a").unwrap_err(),
///     "Enter a full link starting with https:// (e.g. https://github.com/you/project)."
/// );
/// assert_eq!(check("https://localhost/").unwrap_err(), "Link must use a public domain name (e.g. https://github.com/you/project).");
/// ```
///
/// # Errors
/// The first check that fails, in Django's order and wording.
pub fn validate_safe_url(value: &str, max_len: usize, example: &str) -> Result<String, String> {
    let candidate = platform::py::strip(value);
    if candidate.is_empty() {
        return Err("Link is required.".into());
    }
    if candidate.chars().count() > max_len {
        return Err(format!("Value exceeds maximum allowed length of {max_len} characters."));
    }
    if candidate.chars().any(|c| is_control(c) || is_space(c)) {
        return Err("Link must not contain spaces or control characters.".into());
    }
    if candidate.contains('\\') {
        return Err("Link must not contain backslashes.".into());
    }
    let Some(rest) = strip_https(candidate) else {
        return Err(format!("Enter a full link starting with https:// (e.g. {example})."));
    };
    let parts = Netloc::split(rest).ok_or("Enter a valid link.")?;
    let Some(host) = parts.hostname() else { return Err("Link must include a domain.".into()) };
    if parts.has_user_info() {
        return Err("Link must not contain credentials.".into());
    }
    if parts.port() == Some(0) {
        return Err("Link has an invalid port.".into());
    }
    if host.parse::<IpAddr>().is_ok() {
        return Err(format!("Link must use a domain name, not an IP address (e.g. {example})."));
    }
    let invalid = || "Link has an invalid domain name.".to_owned();
    let ascii = idna::to_ascii(&host).ok_or_else(invalid)?;
    let labels: Vec<&str> = ascii.split('.').collect();
    if ascii.len() > 253 || !labels.iter().all(|l| is_host_label(l)) {
        return Err(invalid());
    }
    if labels.len() < 2 || !labels.last().is_some_and(|tld| is_tld(tld)) {
        return Err(format!("Link must use a public domain name (e.g. {example})."));
    }
    Ok(candidate.to_owned())
}

/// `_CONTROL_CHAR_PATTERN`: `[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]`.
fn is_control(c: char) -> bool {
    matches!(c, '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f' | '\x7f')
}

/// The text after `https://` (any case), the only scheme accepted.
fn strip_https(candidate: &str) -> Option<&str> {
    let head = candidate.get(..8)?;
    head.eq_ignore_ascii_case("https://").then(|| &candidate[8..])
}

/// `_HOST_LABEL_PATTERN`: 1-63 ASCII letters, digits or hyphens, not
/// starting or ending with a hyphen (lowercase; the host is lowered).
fn is_host_label(label: &str) -> bool {
    let b = label.as_bytes();
    let ldh = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-';
    (1..=63).contains(&b.len()) && b.iter().all(ldh) && b[0] != b'-' && b[b.len() - 1] != b'-'
}

/// `_TLD_PATTERN`: 2-63 letters, or `xn--` and 1-59 letters, digits or hyphens.
fn is_tld(label: &str) -> bool {
    if let Some(ace) = label.strip_prefix("xn--") {
        return (1..=59).contains(&ace.len())
            && ace.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
    }
    (2..=63).contains(&label.len()) && label.bytes().all(|c| c.is_ascii_lowercase())
}

/// The network location of an `https://` link, as `urlsplit` cuts it.
#[derive(Debug, PartialEq, Eq)]
struct Netloc<'a> {
    /// Text before the last `@`, when there is one.
    user_info: Option<&'a str>,
    /// The host as written (inside brackets for an IPv6 literal).
    host: &'a str,
    /// The text after the port's `:`, `None` when empty or absent.
    port: Option<&'a str>,
}

impl<'a> Netloc<'a> {
    /// Splits the text after `https://`; `None` where `urlparse` raises
    /// `ValueError` (unbalanced or invalid brackets, or a netloc that NFKC
    /// turns into URL delimiters).
    fn split(rest: &'a str) -> Option<Self> {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let netloc = &rest[..end];
        if netloc.contains('[') != netloc.contains(']') || !nfkc_safe(netloc) {
            return None;
        }
        let (user_info, host_port) = match netloc.rsplit_once('@') {
            Some((info, hp)) => (Some(info), hp),
            None => (None, netloc),
        };
        let (host, port) = match host_port.split_once('[') {
            Some((before, bracketed)) => {
                let (host, after) = bracketed.split_once(']').unwrap_or((bracketed, ""));
                if !before.is_empty() || !(after.is_empty() || after.starts_with(':')) {
                    return None;
                }
                (host, after.split_once(':').map_or("", |(_, p)| p))
            }
            None => host_port.split_once(':').unwrap_or((host_port, "")),
        };
        // `_check_bracketed_netloc` checks the host whenever the netloc
        // holds brackets, even when they sit in the user info.
        if netloc.contains('[') && !bracketed_host_ok(host) {
            return None;
        }
        Some(Self { user_info, host, port: (!port.is_empty()).then_some(port) })
    }

    /// `parsed.hostname`: lowered, `None` when empty.
    fn hostname(&self) -> Option<String> {
        (!self.host.is_empty()).then(|| self.host.to_lowercase())
    }

    /// `parsed.username is not None or parsed.password is not None`.
    fn has_user_info(&self) -> bool {
        self.user_info.is_some()
    }

    /// `parsed.port`, with the validator's 0 for one that does not parse
    /// or is out of range.
    fn port(&self) -> Option<u32> {
        let port = self.port?;
        let ok = port.bytes().all(|b| b.is_ascii_digit());
        Some(if ok { port.parse::<u32>().ok().filter(|p| *p <= 65535).unwrap_or(0) } else { 0 })
    }
}

/// `_check_bracketed_host`: an IPv6 address or an `IPvFuture` form.
fn bracketed_host_ok(host: &str) -> bool {
    if let Some(future) = host.strip_prefix('v') {
        let Some((hex, tail)) = future.split_once('.') else { return false };
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) && !tail.is_empty();
    }
    matches!(host.parse::<IpAddr>(), Ok(IpAddr::V6(_)))
}

/// `_checknetloc`: false when NFKC turns a non-ASCII netloc's text into
/// one of `/?#@:` (such as U+2100 → `a/c`).
fn nfkc_safe(netloc: &str) -> bool {
    if netloc.is_ascii() {
        return true;
    }
    let n: String = netloc.chars().filter(|c| !matches!(c, '@' | ':' | '#' | '?')).collect();
    let folded: String = n.nfkc().collect();
    folded == n || !folded.contains(['/', '?', '#', '@', ':'])
}

#[cfg(test)]
mod tests;
