//! The bodies of `POST ig-chapters/` and `PATCH ig-chapters/<chapter_id>/` (`CampusIGChapterCreateSerializer`
//! and `CampusIGChapterUpdateSerializer`), one reader per field so the view can add each field's database
//! checks in DRF's field order ([`CREATE_KEYS`], [`UPDATE_KEYS`]).
//!
//! As every serializer of the project, a body with a key outside the form answers only "Unknown field."
//! for each such key. Errors go in the envelope's `message`, as Django sent them.

use platform::form::{Body, CharSpec, REQUIRED, boolean_field, char_field, pk_text};
use platform::py;
use serde_json::Value;

use crate::fields::{self, Sent, sent};

/// The create form's keys, in DRF's order.
pub const CREATE_KEYS: [&str; 4] = ["ig", "description", "icon_link", "lead"];
/// The update form's keys, in DRF's order.
pub const UPDATE_KEYS: [&str; 4] = ["description", "icon_link", "lead", "is_active"];
/// `icon_link`'s `max_length`.
pub const ICON_LINK_MAX: usize = 500;
/// `validate_ig`'s refusal.
pub const ACTIVE_EXISTS: &str = "An active IG chapter already exists for this campus and IG.";
/// `validate_lead`'s refusal.
pub const NOT_MEMBER: &str = "The lead must be a member of this campus.";

/// `description`: a `TextField(null=True, blank=True)`.
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

/// The `SlugRelatedField(slug_field="muid")` refusal of a muid no account has.
///
/// ```
/// assert_eq!(campus::chapters::form::no_such_muid("a@mulearn"), "Object with muid=a@mulearn does not exist.");
/// ```
pub fn no_such_muid(muid: &str) -> String {
    format!("Object with muid={muid} does not exist.")
}

/// `ig`: a required interest group key.
///
/// ```
/// use campus::chapters::form::ig;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v| Body::from_json(json!({"ig": v}).as_object().unwrap().clone());
/// assert_eq!(ig(&body(json!("g1"))), Ok("g1".into()));
/// assert_eq!(ig(&body(json!(""))), Err("This field may not be null.".into()));
/// assert_eq!(ig(&Body::default()), Err("This field is required.".into()));
/// ```
///
/// # Errors
/// DRF's message.
pub fn ig(body: &Body) -> Result<String, String> {
    let v = body.get("ig").ok_or_else(|| REQUIRED.to_owned())?;
    pk_text(v, false)?.ok_or_else(|| platform::form::NULL.to_owned())
}

/// `description`, when sent: text (blank kept) or null.
///
/// # Errors
/// DRF's message.
pub fn description(body: &Body) -> Result<Sent<String>, String> {
    sent(body, "description", |v| char_field(v, &DESCRIPTION))
}

/// `icon_link`, when sent: an `http(s)` link of at most [`ICON_LINK_MAX`] characters, blank or null.
///
/// # Errors
/// Every failing validator's message.
pub fn icon_link(body: &Body) -> Result<Sent<String>, Vec<String>> {
    sent(body, "icon_link", |v| fields::url(v, ICON_LINK_MAX, true, true))
}

/// `lead`, when sent: a muid, or `None` for null and `""` (the related field's empty value). Other JSON is
/// looked up as Python's `str()` of it, as Django did.
///
/// ```
/// use campus::chapters::form::lead;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v| Body::from_json(json!({"lead": v}).as_object().unwrap().clone());
/// assert_eq!(lead(&body(json!("a@mulearn"))), Some(Some("a@mulearn".into())));
/// assert_eq!(lead(&body(json!(""))), Some(None));
/// assert_eq!(lead(&body(json!(null))), Some(None));
/// assert_eq!(lead(&body(json!(7))), Some(Some("7".into())));
/// assert_eq!(lead(&Body::default()), None);
/// ```
pub fn lead(body: &Body) -> Sent<String> {
    body.get("lead").map(|v| match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        other => Some(py::to_str(other)),
    })
}

/// `is_active`, when sent.
///
/// ```
/// use campus::chapters::form::is_active;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v| Body::from_json(json!({"is_active": v}).as_object().unwrap().clone());
/// assert_eq!(is_active(&body(json!("false"))), Ok(Some(false)));
/// assert_eq!(is_active(&body(json!(null))), Err("This field may not be null.".into()));
/// assert_eq!(is_active(&Body::default()), Ok(None));
/// ```
///
/// # Errors
/// DRF's message.
pub fn is_active(body: &Body) -> Result<Option<bool>, String> {
    Ok(sent(body, "is_active", |v| boolean_field(v, false))?.flatten())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: Value) -> Body {
        let Value::Object(map) = v else { panic!("not an object") };
        Body::from_json(map)
    }

    #[test]
    fn text_fields_tell_absent_from_null() {
        assert_eq!(description(&body(json!({}))), Ok(None));
        assert_eq!(description(&body(json!({"description": null}))), Ok(Some(None)));
        assert_eq!(description(&body(json!({"description": "  hi "}))), Ok(Some(Some("hi".into()))));
        assert_eq!(description(&body(json!({"description": ""}))), Ok(Some(Some(String::new()))));
        assert!(description(&body(json!({"description": ["x"]}))).is_err());
        assert_eq!(icon_link(&body(json!({}))), Ok(None));
        assert_eq!(icon_link(&body(json!({"icon_link": null}))), Ok(Some(None)));
        assert_eq!(icon_link(&body(json!({"icon_link": "nope"}))), Err(vec![platform::form::INVALID_URL.to_owned()]));
        let long = format!("https://x.org/{}", "a".repeat(ICON_LINK_MAX));
        assert_eq!(icon_link(&body(json!({"icon_link": long}))).unwrap_err().len(), 1);
    }

    #[test]
    fn the_group_key_refuses_bools() {
        assert_eq!(ig(&body(json!({"ig": true}))), Err("Incorrect type. Expected pk value, received bool.".into()));
        assert_eq!(ig(&body(json!({"ig": null}))), Err(platform::form::NULL.into()));
        assert_eq!(ig(&body(json!({"ig": 5}))), Ok("5".into()));
    }

    #[test]
    fn the_keys_are_django_field_order() {
        assert_eq!(CREATE_KEYS, ["ig", "description", "icon_link", "lead"]);
        assert_eq!(UPDATE_KEYS, ["description", "icon_link", "lead", "is_active"]);
        assert_eq!(is_active(&body(json!({"is_active": "maybe"}))), Err("Must be a valid boolean.".into()));
    }
}
