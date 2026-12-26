//! The media worker settings (Django's `MEDIA_*` names): all five set turns
//! uploads through the worker on, none leaves them off, and any other mix
//! stops the server at startup, naming the missing settings (never values).

use anyhow::{Result, bail};

use super::{Secret, Vars};

/// The five settings, in the order errors name them.
pub const NAMES: [&str; 5] = [
    "MEDIA_GRANT_PRIVATE_KEY",
    "MEDIA_GRANT_KEY_ID",
    "MEDIA_WORKER_URL",
    "MEDIA_PUBLIC_BASE_URL",
    "MEDIA_SERVICE_SECRET",
];

/// How the API reaches the media worker. `MEDIA_PUBLIC_BASE_URL` stays in
/// [`super::Settings::media_public_base_url`], which image links read.
#[derive(Debug, Clone)]
pub struct MediaSettings {
    /// The PEM P-256 key upload grants are signed with (`MEDIA_GRANT_PRIVATE_KEY`).
    pub grant_private_key: Secret,
    /// The `kid` of every grant (`MEDIA_GRANT_KEY_ID`).
    pub grant_key_id: String,
    /// The worker's origin (`MEDIA_WORKER_URL`): https, or a 127.0.0.1 URL
    /// for local fakes.
    pub worker_url: String,
    /// The key the worker sends as `X-Media-Service-Key`, which also seals
    /// storage keys in grants (`MEDIA_SERVICE_SECRET`).
    pub service_secret: Secret,
}

/// Whether `url` may be the worker's origin: https with a host, or plain
/// http on 127.0.0.1 (tests).
///
/// ```
/// use platform::config::worker_url_ok;
/// assert!(worker_url_ok("https://media.example.org"));
/// assert!(worker_url_ok("http://127.0.0.1:9001/"));
/// assert!(!worker_url_ok("http://media.example.org") && !worker_url_ok("http://localhost:9001"));
/// assert!(!worker_url_ok("ftp://127.0.0.1") && !worker_url_ok("media.example.org"));
/// ```
pub fn worker_url_ok(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else { return false };
    match parsed.scheme() {
        "https" => parsed.host_str().is_some_and(|h| !h.is_empty()),
        "http" => parsed.host_str() == Some("127.0.0.1"),
        _ => false,
    }
}

/// The media settings read through `v`: `None` when none is set.
pub(super) fn read<F: Fn(&str) -> Option<String>>(v: &Vars<F>) -> Result<Option<MediaSettings>> {
    let missing: Vec<&str> = NAMES.into_iter().filter(|n| v.non_empty(n).is_none()).collect();
    if missing.len() == NAMES.len() {
        return Ok(None);
    }
    if !missing.is_empty() {
        bail!("media settings incomplete, missing {}: set all of {} or none", missing.join(", "), NAMES.join(", "));
    }
    let worker_url = v.non_empty("MEDIA_WORKER_URL").unwrap_or_default();
    if !worker_url_ok(&worker_url) {
        bail!("MEDIA_WORKER_URL must be an https URL");
    }
    let get = |n: &str| v.non_empty(n).unwrap_or_default();
    Ok(Some(MediaSettings {
        grant_private_key: Secret(get("MEDIA_GRANT_PRIVATE_KEY")),
        grant_key_id: get("MEDIA_GRANT_KEY_ID"),
        worker_url,
        service_secret: Secret(get("MEDIA_SERVICE_SECRET")),
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const ALL: [(&str, &str); 5] = [
        ("MEDIA_GRANT_PRIVATE_KEY", "pem-7"),
        ("MEDIA_GRANT_KEY_ID", "kid-1"),
        ("MEDIA_WORKER_URL", "https://media.example.org"),
        ("MEDIA_PUBLIC_BASE_URL", "https://img.example.org"),
        ("MEDIA_SERVICE_SECRET", "svc-9"),
    ];

    fn read_pairs(pairs: &[(&str, &str)]) -> Result<Option<MediaSettings>> {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        read(&Vars(|k: &str| map.get(k).map(|v| (*v).to_owned())))
    }

    #[test]
    fn all_five_turn_the_worker_on_and_secrets_stay_hidden() {
        let s = read_pairs(&ALL).unwrap().unwrap();
        assert_eq!((s.grant_key_id.as_str(), s.worker_url.as_str()), ("kid-1", "https://media.example.org"));
        assert!(s.grant_private_key.matches("pem-7") && s.service_secret.matches("svc-9"));
        let printed = format!("{s:?}");
        assert!(!printed.contains("pem-7") && !printed.contains("svc-9"));
    }

    #[test]
    fn none_or_empty_leaves_it_off() {
        assert!(read_pairs(&[]).unwrap().is_none());
        let empty: Vec<(&str, &str)> = NAMES.iter().map(|n| (*n, "")).collect();
        assert!(read_pairs(&empty).unwrap().is_none());
    }

    #[test]
    fn a_partial_set_names_what_is_missing_and_no_value() {
        let some = &ALL[..2];
        let err = read_pairs(some).unwrap_err().to_string();
        assert!(
            err.starts_with(
                "media settings incomplete, missing MEDIA_WORKER_URL, MEDIA_PUBLIC_BASE_URL, MEDIA_SERVICE_SECRET:"
            ),
            "{err}"
        );
        assert!(!err.contains("pem-7") && !err.contains("kid-1"));
        let one_empty: Vec<(&str, &str)> =
            ALL.iter().map(|&(k, v)| if k == "MEDIA_SERVICE_SECRET" { (k, "") } else { (k, v) }).collect();
        assert!(read_pairs(&one_empty).unwrap_err().to_string().contains("missing MEDIA_SERVICE_SECRET:"));
    }

    #[test]
    fn the_worker_must_be_https_or_a_local_fake() {
        let with = |url: &'static str| {
            let pairs: Vec<(&str, &str)> =
                ALL.iter().map(|&(k, v)| if k == "MEDIA_WORKER_URL" { (k, url) } else { (k, v) }).collect();
            read_pairs(&pairs)
        };
        assert_eq!(with("http://media.example.org").unwrap_err().to_string(), "MEDIA_WORKER_URL must be an https URL");
        assert!(with("http://127.0.0.1:9").unwrap().is_some());
        assert!(with("not a url").is_err());
    }
}
