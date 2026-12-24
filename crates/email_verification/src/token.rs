//! The signup token: proof that a code for an address was entered, which
//! `POST register/` takes in `email_verification_token`.
//!
//! A [`platform::signed`] token for the normalised address, valid an hour.
//! The address is not in the token; the signup supplies it, so a token
//! proves only the address it was made for.

use platform::config::Secret;
use platform::signed;
use serde_json::Value;

use crate::address;

/// Seconds a token is valid.
pub const TTL: i64 = 3600;

const PURPOSE: &str = "email-verification.signup";

/// A token for `email` (normalised) made at `now` (Unix seconds).
pub fn make(secret: &Secret, email: &str, now: i64) -> String {
    signed::seal(secret, PURPOSE, &address::normalize(email), now + TTL)
}

/// Whether `token` proves `email` at `now`. Anything but text proves nothing.
///
/// ```
/// use email_verification::token::{TTL, make, proves};
/// use platform::config::Secret;
/// use serde_json::json;
/// let key = Secret::new("k");
/// let t = json!(make(&key, " Asha@Example.com", 100));
/// assert!(proves(&key, Some(&t), "asha@example.com", 100));
/// assert!(proves(&key, Some(&t), "ASHA@example.com ", 100 + TTL), "normalised; valid through its last second");
/// assert!(!proves(&key, Some(&t), "asha@example.com", 101 + TTL), "expired");
/// assert!(!proves(&key, Some(&t), "other@example.com", 100));
/// assert!(!proves(&Secret::new("other"), Some(&t), "asha@example.com", 100));
/// for junk in [None, Some(json!(null)), Some(json!(5)), Some(json!(""))] {
///     assert!(!proves(&key, junk.as_ref(), "asha@example.com", 100));
/// }
/// ```
pub fn proves(secret: &Secret, token: Option<&Value>, email: &str, now: i64) -> bool {
    let Some(token) = token.and_then(Value::as_str) else { return false };
    let email = address::normalize(email);
    !email.is_empty() && signed::check(secret, PURPOSE, &email, token, now)
}
