//! Email addresses as verification sees them: normalised where they enter,
//! checked, and masked for logs and answers.

use serde_json::Value;

/// `user.email` is `VARCHAR(200)`.
pub const MAX_LENGTH: usize = 200;

/// Trimmed and lowercased: two addresses that normalise equal are one inbox.
///
/// ```
/// use email_verification::address::normalize;
/// assert_eq!(normalize("  Asha@Example.COM "), "asha@example.com");
/// ```
pub fn normalize(email: &str) -> String {
    email.trim().to_lowercase()
}

/// [`normalize`] for a body value: anything but text (JSON can carry any
/// type) is `""`.
///
/// ```
/// use email_verification::address::normalize_value;
/// use serde_json::json;
/// assert_eq!(normalize_value(Some(&json!(" A@B.org "))), "a@b.org");
/// for other in [None, Some(json!(null)), Some(json!(5)), Some(json!(["a@b.org"]))] {
///     assert_eq!(normalize_value(other.as_ref()), "");
/// }
/// ```
pub fn normalize_value(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).map(normalize).unwrap_or_default()
}

/// Whether a normalised address is one an account can have: Django's
/// `EmailValidator` and the column's length.
///
/// ```
/// use email_verification::address::is_valid;
/// assert!(is_valid("asha@example.com"));
/// assert!(!is_valid(""));
/// assert!(!is_valid("asha@"));
/// assert!(!is_valid(&format!("{}@example.com", "a".repeat(189))), "201 characters");
/// assert!(is_valid(&format!("{}@example.com", "a".repeat(188))), "200 characters");
/// ```
pub fn is_valid(email: &str) -> bool {
    !email.is_empty() && email.chars().count() <= MAX_LENGTH && platform::form::email_ok(email)
}

/// `a•••@gmail.com`: enough to recognise, not enough to harvest.
///
/// ```
/// use email_verification::address::mask;
/// assert_eq!(mask("Asha@Example.com"), "a•••@example.com");
/// assert_eq!(mask("ünal@x.org"), "ü•••@x.org");
/// assert_eq!(mask("@x.org"), "•••");
/// assert_eq!(mask("nobody"), "•••");
/// ```
pub fn mask(email: &str) -> String {
    let email = normalize(email);
    match email.split_once('@') {
        Some((local, domain)) if !local.is_empty() => {
            let first = local.chars().next().map(String::from).unwrap_or_default();
            format!("{first}•••@{domain}")
        }
        _ => "•••".to_owned(),
    }
}
