//! The link checks and the slug of `EventWriteSerializer`
//! (`_require_full_url`, `_is_grandfatherable`, `validate_venue_maps_url`,
//! Django's `slugify`).

use unicode_normalization::UnicodeNormalization;

/// The example in the registration URL's refusal.
pub const REGISTRATION_EXAMPLE: &str = "https://mulearn.org/register";

/// The example in the online link's refusal.
pub const ONLINE_EXAMPLE: &str = "https://meet.google.com/abc-defg-hij";

/// The example in the maps URL's first refusal.
pub const MAPS_EXAMPLE: &str = "https://maps.google.com/...";

/// `urlparse(url)`'s netloc and path, for a URL with a `scheme://`.
fn netloc_path(url: &str) -> (&str, &str) {
    let rest = url.split_once("://").map_or("", |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    rest.split_once('/').map_or((rest, ""), |(host, _)| (host, &rest[host.len()..]))
}

/// The refusal of a link that is not a full `http(s)` URL
/// (`_require_full_url`); `None` for a good or empty one.
///
/// ```
/// use events::dash::form::links::full_url_error;
/// assert_eq!(full_url_error("HTTPS://x.org/a", "e"), None);
/// assert_eq!(full_url_error("", "e"), None);
/// assert_eq!(full_url_error("x.org/a", "https://e").unwrap(), "Enter a full link starting with https:// (e.g. https://e).");
/// assert!(full_url_error("https:///a", "e").is_some() && full_url_error("ftp://x.org", "e").is_some());
/// ```
pub fn full_url_error(value: &str, example: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    let candidate = platform::py::strip(value);
    let http = candidate.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || candidate.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    (!http || netloc_path(candidate).0.is_empty())
        .then(|| format!("Enter a full link starting with https:// (e.g. {example})."))
}

/// Whether an unchanged stored link may skip the check
/// (`_is_grandfatherable`): it has no scheme at all.
///
/// ```
/// use events::dash::form::links::grandfathered;
/// assert!(grandfathered("mulearn.org/register") && grandfathered(""));
/// assert!(!grandfathered("javascript://x") && !grandfathered(" http://x"));
/// ```
pub fn grandfathered(value: &str) -> bool {
    let v = platform::py::strip(value);
    let Some((scheme, _)) = v.split_once("://") else { return true };
    let mut chars = scheme.chars();
    !(chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
}

/// `google.com` or `google.co.<two letters>` after `prefix`.
fn google_host(host: &str, prefix: &str) -> bool {
    let Some(tld) = host.strip_prefix(prefix) else { return false };
    tld == "com"
        || tld.strip_prefix("co.").is_some_and(|cc| cc.len() == 2 && cc.bytes().all(|b| b.is_ascii_lowercase()))
}

/// The refusal of a maps link that is not Google Maps
/// (`validate_venue_maps_url`); `None` for a good or empty one.
///
/// ```
/// use events::dash::form::links::maps_error;
/// assert_eq!(maps_error("https://maps.google.co.in/x"), None);
/// assert_eq!(maps_error("https://www.google.com/maps/place"), None);
/// assert_eq!(maps_error("https://goo.gl/maps/x"), None);
/// assert!(maps_error("https://google.com/search").unwrap().contains("www.google.com/maps"));
/// assert!(maps_error("https://maps.example.com/x").unwrap().contains("goo.gl/maps"));
/// ```
pub fn maps_error(value: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    if let Some(e) = full_url_error(value, MAPS_EXAMPLE) {
        return Some(e);
    }
    let (netloc, path) = netloc_path(platform::py::strip(value));
    let lower = netloc.to_lowercase();
    let host = lower.strip_prefix("www.").unwrap_or(&lower);
    if !(google_host(host, "maps.google.") || google_host(host, "google.") || host == "goo.gl") {
        return Some(
            "Only Google Maps URLs are accepted (e.g. https://maps.google.com/... or https://goo.gl/maps/...).".into(),
        );
    }
    (google_host(host, "google.") && !path.to_lowercase().starts_with("/maps"))
        .then(|| "Only Google Maps URLs are accepted (e.g. https://www.google.com/maps/...).".into())
}

/// Django's `slugify`: ASCII after NFKD, lower case, word characters,
/// spaces and hyphens kept, runs of spaces and hyphens joined by one
/// hyphen, hyphens and underscores trimmed.
///
/// ```
/// use events::dash::form::links::slugify;
/// assert_eq!(slugify("  Héllo,  World -- 2026_ "), "hello-world-2026");
/// assert_eq!(slugify("தமிழ்"), "");
/// ```
pub fn slugify(title: &str) -> String {
    // Python's `\s` also takes the ASCII separators U+001C..U+001F.
    let space = |c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c);
    let ascii: String = title.nfkd().filter(char::is_ascii).collect::<String>().to_lowercase();
    let kept = ascii.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || space(*c));
    let mut out = String::new();
    let mut gap = false;
    for c in kept {
        if c == '-' || space(c) {
            gap = true;
        } else {
            if gap {
                out.push('-');
            }
            gap = false;
            out.push(c);
        }
    }
    if gap {
        out.push('-');
    }
    out.trim_matches(['-', '_']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netloc_and_path_follow_urlparse() {
        assert_eq!(netloc_path("https://a.b:80/x/y?q#f"), ("a.b:80", "/x/y"));
        assert_eq!(netloc_path("https://a.b?q"), ("a.b", ""));
        assert_eq!(netloc_path("nothing"), ("", ""));
    }

    #[test]
    fn a_port_or_a_user_is_not_a_google_host() {
        assert!(maps_error("https://maps.google.com:443/x").is_some());
        assert!(maps_error("https://u@maps.google.com/x").is_some());
        assert!(maps_error("https://maps.google.co.IN/x").is_none());
    }

    #[test]
    fn slug_edges() {
        assert_eq!(slugify("--a--b__"), "a-b");
        assert_eq!(slugify("a\u{1c}b"), "a-b");
        assert_eq!(slugify(""), "");
    }
}
