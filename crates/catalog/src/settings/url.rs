//! Django's `URLValidator(schemes=["http", "https"])` (Django 4.2,
//! `django/core/validators.py`), for the app's store links.
//!
//! The regular expression is matched by hand, piece by piece: the scheme,
//! optional `user[:password]@`, the host (IPv4, a bracketed IPv6, a
//! dotted name ending in a letters-only top-level label or `xn--`, or
//! `localhost`), an optional port of 1 to 5 digits and a path, query or
//! fragment without white space. A bracketed IPv6 host must parse, and an
//! unbalanced bracket is refused as `urlsplit` refuses it.
//!
//! Not ported: Django's second try with the host converted to punycode,
//! which only matters for hosts with characters past U+FFFF.

use platform::py::is_space;

/// Django's `max_length`.
const MAX_LENGTH: usize = 2048;

/// The longest host name (RFC 1034).
const MAX_HOST: usize = 253;

/// Whether `value` passes Django's `URLValidator` with schemes http and
/// https.
///
/// ```
/// use catalog::settings::url::valid;
/// assert!(valid("https://play.google.com/store/apps/details?id=org.mulearn.app"));
/// assert!(valid("HTTP://localhost:8000/x"));
/// assert!(valid("http://user:pw@10.0.0.1:65535#top"));
/// assert!(valid("https://[::1]/"));
/// assert!(valid("https://example.xn--p1ai."));
/// assert!(!valid("https://intranet/"));
/// assert!(!valid("ftp://example.com"));
/// assert!(!valid("https://exa mple.com"));
/// assert!(!valid("https://-bad.com"));
/// assert!(!valid("https://example.c0m"));
/// assert!(!valid("https://256.1.1.1"));
/// assert!(!valid("https://[::g]/"));
/// assert!(!valid("https://u[@example.com"));
/// ```
pub fn valid(value: &str) -> bool {
    if value.chars().count() > MAX_LENGTH || value.contains(['\t', '\r', '\n']) {
        return false;
    }
    let Some((scheme, rest)) = value.split_once("://") else { return false };
    if !matches!(scheme.to_lowercase().as_str(), "http" | "https") {
        return false;
    }
    let netloc = rest.split(['/', '?', '#']).next().unwrap_or("");
    if netloc.contains('[') != netloc.contains(']') {
        return false;
    }
    if !after_scheme(rest) {
        return false;
    }
    if let Some(inner) = bracketed(netloc)
        && inner.parse::<std::net::Ipv6Addr>().is_err()
    {
        return false;
    }
    hostname(netloc).is_some_and(|h| h.chars().count() <= MAX_HOST)
}

/// `(?:[^\s:@/]+(?::[^\s:@/]*)?@)?` then the host, port and path.
fn after_scheme(rest: &str) -> bool {
    let with_user = rest.split_once('@').filter(|(user, _)| userinfo(user)).map(|(_, host)| host);
    host_onwards(rest) || with_user.is_some_and(host_onwards)
}

/// `[^\s:@/]+(?::[^\s:@/]*)?`, the whole of `text`.
fn userinfo(text: &str) -> bool {
    let plain = |s: &str| !s.chars().any(|c| is_space(c) || matches!(c, ':' | '@' | '/'));
    match text.split_once(':') {
        Some((user, password)) => !user.is_empty() && plain(user) && plain(password),
        None => !text.is_empty() && plain(text),
    }
}

/// A host, then `(?::[0-9]{1,5})?(?:[/?#][^\s]*)?` to the end.
fn host_onwards(s: &str) -> bool {
    let end = if s.starts_with('[') {
        match s.find(']') {
            Some(close) if close > 1 && s[1..close].chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') => {
                close + 1
            }
            _ => return false,
        }
    } else {
        // Host characters never include what may follow a host, so the host
        // is the longest run of them.
        let end = s.find(|c: char| !host_char(c)).unwrap_or(s.len());
        if !name_or_ip(&s[..end]) {
            return false;
        }
        end
    };
    port_onwards(&s[end..])
}

/// `(?::[0-9]{1,5})?(?:[/?#][^\s]*)?` to the end.
fn port_onwards(s: &str) -> bool {
    let tail = match s.strip_prefix(':') {
        Some(port) => {
            let digits = port.bytes().take_while(u8::is_ascii_digit).count();
            if !(1..=5).contains(&digits) {
                return false;
            }
            &port[digits..]
        }
        None => s,
    };
    tail.is_empty() || (tail.starts_with(['/', '?', '#']) && !tail.chars().any(is_space))
}

/// A letter or digit of the regex's classes: ASCII (any case) or
/// U+00A1 to U+FFFF.
fn letter(c: char, digits: bool) -> bool {
    c.is_ascii_alphabetic() || (digits && c.is_ascii_digit()) || ('\u{a1}'..='\u{ffff}').contains(&c)
}

/// A character a host name, an IPv4 address or `localhost` may hold.
fn host_char(c: char) -> bool {
    letter(c, true) || c == '-' || c == '.'
}

/// The non-bracketed host alternatives: IPv4, a dotted name, `localhost`.
fn name_or_ip(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || ipv4(host) || dotted(host)
}

/// Four dot-separated numbers 0 to 255 with no leading zero.
///
/// ```
/// use catalog::settings::url::ipv4;
/// assert!(ipv4("0.10.200.255"));
/// assert!(!ipv4("01.1.1.1"));
/// assert!(!ipv4("1.1.1"));
/// ```
pub fn ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.bytes().all(|b| b.is_ascii_digit())
                && (*p == "0" || !p.starts_with('0'))
                && p.parse::<u16>().is_ok_and(|n| n <= 255)
        })
}

/// `hostname domain* tld`: labels of 1 to 63 letters, digits and inner
/// dashes, then a top-level label of 2 to 63 letters and inner dashes (or
/// `xn--` and 1 to 59 letters or digits), and one optional trailing dot.
fn dotted(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    let labels: Vec<&str> = host.split('.').collect();
    let Some((tld, names)) = labels.split_last() else { return false };
    let edges = |l: &str| !l.starts_with('-') && !l.ends_with('-');
    let name =
        |l: &&str| (1..=63).contains(&l.chars().count()) && edges(l) && l.chars().all(|c| letter(c, true) || c == '-');
    let top =
        (2..=63).contains(&tld.chars().count()) && edges(tld) && tld.chars().all(|c| letter(c, false) || c == '-');
    let puny = tld.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("xn--"))
        && (1..=59).contains(&(tld.len() - 4))
        && tld[4..].bytes().all(|b| b.is_ascii_alphanumeric());
    !names.is_empty() && names.iter().all(name) && (top || puny)
}

/// The inside of `[...]` when the whole net location is `[...]` with an
/// optional port (Django's second IPv6 check).
fn bracketed(netloc: &str) -> Option<&str> {
    let inner = netloc.strip_prefix('[')?;
    let (ip, after) = inner.split_once(']')?;
    let port_ok = match after.strip_prefix(':') {
        Some(port) => (1..=5).contains(&port.len()) && port.bytes().all(|b| b.is_ascii_digit()),
        None => after.is_empty(),
    };
    (!ip.is_empty() && port_ok).then_some(ip)
}

/// `urlsplit(...).hostname`: after any `user@`, without the port or the
/// brackets; `None` when empty.
fn hostname(netloc: &str) -> Option<&str> {
    let host = netloc.rsplit_once('@').map_or(netloc, |(_, h)| h);
    let host = match host.strip_prefix('[') {
        Some(inner) => inner.split_once(']').map_or(inner, |(h, _)| h),
        None => host.split_once(':').map_or(host, |(h, _)| h),
    };
    (!host.is_empty()).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn labels_follow_the_regex_lengths() {
        assert!(valid(&format!("https://{}.com", "a".repeat(63))));
        assert!(!valid(&format!("https://{}.com", "a".repeat(64))));
        assert!(valid(&format!("https://a.{}", "b".repeat(63))));
        assert!(!valid(&format!("https://a.{}", "b".repeat(64))));
        assert!(!valid("https://a.b"));
        assert!(!valid("https://a..com"));
        assert!(!valid("https://a.com.."));
        assert!(!valid("https://a.-com"));
        assert!(valid("https://müller.de"));
        assert!(valid("https://a-b.c-d.org"));
    }

    #[test]
    fn ports_paths_and_users_follow_the_regex() {
        assert!(valid("https://a.com:1"));
        assert!(!valid("https://a.com:"));
        assert!(!valid("https://a.com:123456"));
        assert!(!valid("https://a.com:80x"));
        assert!(valid("https://a.com?q=1"));
        assert!(!valid("https://a.com/x y"));
        assert!(!valid("https://a.com/x\u{a0}y"));
        assert!(valid("https://u@a.com"));
        assert!(!valid("https://:p@a.com"));
        assert!(!valid("https://u:p:q@a.com"));
        assert!(valid("https://a?b@c.com"));
        assert!(!valid("https://"));
        assert!(!valid("https://a.com\n"));
        assert!(!valid("mailto://a.com"));
    }

    #[test]
    fn bracketed_hosts_are_checked_twice() {
        assert!(valid("http://[2001:db8::1]:8080/x"));
        assert!(!valid("http://[]/"));
        assert!(!valid("http://[1:2:3]/"));
        assert!(!valid("http://[::1/"));
        assert_eq!(bracketed("[::1]:80"), Some("::1"));
        assert_eq!(bracketed("u@[::1]"), None);
        assert_eq!(hostname("u:p@Host.com:80"), Some("Host.com"));
        assert_eq!(hostname("[::1]:80"), Some("::1"));
    }

    proptest! {
        #[test]
        fn white_space_or_a_missing_scheme_never_passes(s in "\\PC{0,40}") {
            let spaced = format!("https://a.com/{s} x");
            let bare = format!("a.com/{s}");
            prop_assert!(!valid(&spaced));
            prop_assert!(!valid(&bare));
        }

        #[test]
        fn a_plain_dotted_name_passes(a in "[a-z0-9]{1,20}", t in "[a-z]{2,10}", p in "[a-zA-Z0-9/_.-]{0,30}") {
            let url = format!("https://{a}.{t}/{p}");
            prop_assert!(valid(&url), "{}", url);
        }
    }
}
