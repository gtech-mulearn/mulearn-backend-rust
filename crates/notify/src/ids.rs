//! Notification ids as Django's `UUIDField` reads them.
//!
//! Django turns an id into a `uuid.UUID` (hyphenated, plain hex, braces,
//! `urn:uuid:`, or a JSON integer) and queries its 32-character hex form.
//! Text that is not a uuid made Django answer 500; here it is an id that
//! matches nothing (W2-NTF-1).
//!
//! `notification` rows written before 2023-07-27 may hold the hyphenated
//! form, which Django could list but never find by id. Lookups here match
//! both forms (W2-NTF-21).

use platform::form::uuid_field;
use serde_json::Value;

/// A new row id: Django's `uuid4().hex`, 32 hex digits.
///
/// ```
/// let (a, b) = (notify::ids::new_hex(), notify::ids::new_hex());
/// assert!(a.len() == 32 && a.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
/// assert_eq!(&a[12..13], "4", "a version 4 uuid");
/// assert_ne!(a, b);
/// ```
pub fn new_hex() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// One parsed id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct NotifId {
    /// 32 lower-case hex digits: how Django stores and queries it.
    pub hex: String,
    /// The hyphenated form: how the feed shows it.
    pub hyphenated: String,
}

impl NotifId {
    /// An id from a JSON value; `None` when Python's `uuid.UUID` refuses it.
    ///
    /// ```
    /// use notify::ids::NotifId;
    /// use serde_json::json;
    /// let id = NotifId::parse(&json!("{6F1C2D3E-0000-4000-8000-0000000000AB}")).unwrap();
    /// assert_eq!(id.hex, "6f1c2d3e0000400080000000000000ab");
    /// assert_eq!(id.hyphenated, "6f1c2d3e-0000-4000-8000-0000000000ab");
    /// assert_eq!(NotifId::parse(&json!(5)).unwrap().hex, "00000000000000000000000000000005");
    /// assert_eq!(NotifId::parse(&json!("nope")), None);
    /// ```
    pub fn parse(v: &Value) -> Option<Self> {
        let hyphenated = uuid_field(v).ok()?;
        Some(Self { hex: hyphenated.replace('-', ""), hyphenated })
    }

    /// An id from a path segment.
    pub fn from_path(text: &str) -> Option<Self> {
        Self::parse(&Value::String(text.to_owned()))
    }

    /// A stored id as the feed shows it: hyphenated when it is a uuid.
    ///
    /// ```
    /// use notify::ids::NotifId;
    /// assert_eq!(NotifId::shown("6f1c2d3e00004000800000000000000a"), "6f1c2d3e-0000-4000-8000-00000000000a");
    /// assert_eq!(NotifId::shown("legacy"), "legacy");
    /// ```
    pub fn shown(stored: &str) -> String {
        Self::from_path(stored).map_or_else(|| stored.to_owned(), |id| id.hyphenated)
    }
}
