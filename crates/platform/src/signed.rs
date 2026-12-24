//! Short-lived signed tokens bound to a purpose and a subject, such as the
//! OAuth `state` of one user's Discord link.
//!
//! A token is `<expires>.<mac>`: the expiry in Unix seconds and an
//! HMAC-SHA256 under the `SECRET_KEY` of `purpose`, `subject` and the expiry.
//! The subject is not in the token: the checker supplies it (the caller's
//! user id), so a token is useless to anyone else and reveals nothing.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::config::Secret;

/// A token for `subject` and `purpose`, valid until `expires` (Unix seconds).
///
/// ```
/// use platform::config::Secret;
/// use platform::signed::{check, seal};
/// let key = Secret::new("k");
/// let token = seal(&key, "discord", "user-1", 1_000);
/// assert!(check(&key, "discord", "user-1", &token, 999));
/// assert!(check(&key, "discord", "user-1", &token, 1_000), "valid through its last second");
/// assert!(!check(&key, "discord", "user-1", &token, 1_001), "expired");
/// assert!(!check(&key, "discord", "user-2", &token, 999), "another subject");
/// assert!(!check(&key, "signup", "user-1", &token, 999), "another purpose");
/// assert!(!check(&Secret::new("other"), "discord", "user-1", &token, 999), "another key");
/// assert!(!check(&key, "discord", "user-1", &token.replacen("1000", "9000", 1), 999), "a moved expiry");
/// for junk in ["", ".", "1000", "1000.", "x.abc", "1000.!!"] {
///     assert!(!check(&key, "discord", "user-1", junk, 999), "{junk:?}");
/// }
/// ```
pub fn seal(secret: &Secret, purpose: &str, subject: &str, expires: i64) -> String {
    format!("{expires}.{}", URL_SAFE_NO_PAD.encode(mac(secret, purpose, subject, expires).finalize().into_bytes()))
}

/// Whether `token` was sealed for `purpose` and `subject` and has not
/// expired at `now` (Unix seconds). The MAC is compared in constant time.
pub fn check(secret: &Secret, purpose: &str, subject: &str, token: &str, now: i64) -> bool {
    let Some((expires, tag)) = token.split_once('.') else { return false };
    let (Ok(expires), Ok(tag)) = (expires.parse::<i64>(), URL_SAFE_NO_PAD.decode(tag)) else { return false };
    now <= expires && mac(secret, purpose, subject, expires).verify_slice(&tag).is_ok()
}

fn mac(secret: &Secret, purpose: &str, subject: &str, expires: i64) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.expose().as_bytes()).expect("HMAC takes any key length");
    // Unit separators: no purpose or subject can run into the next part.
    mac.update(format!("mulearn-rs.signed\u{1f}{purpose}\u{1f}{subject}\u{1f}{expires}").as_bytes());
    mac
}
