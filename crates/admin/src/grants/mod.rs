//! Capability grants (Django `api/dashboard/dynamic_management/`): an Admin
//! grants a dynamic management type to a role (`DynamicRoleAPI`, table
//! `dynamic_role`) or to one account (`DynamicUserAPI`, `dynamic_user`),
//! re-points a grant to another role or account, or revokes it.
//!
//! The writes go through [`platform::capability::Change`]: the row and its
//! audit row (`CAPABILITY_GRANT`, `CAPABILITY_UPDATE`, `CAPABILITY_REVOKE`,
//! W5-DYN-8) in one transaction under row locks (W5-DYN-5), and the cached
//! grants made stale after the commit. This module holds what the two
//! tables' routes share: their names and messages ([`Table`]) and the body
//! checks in Django's order.

pub mod dropdown;
pub mod list;
pub mod write;

use platform::capability::{Grantee, Refusal};
use platform::form::{Body, CharSpec, Errors, REQUIRED};
use sqlx::MySqlConnection;

/// What differs between the role grant routes and the user grant routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Table {
    /// The grant table.
    pub grantee: Grantee,
    /// The body field naming the role or the account on a create.
    pub field: &'static str,
    /// The body field naming it on a re-point.
    pub new_field: &'static str,
    /// Django's noun, as its messages write it.
    pub noun: &'static str,
}

/// `DynamicRoleAPI`.
pub const ROLES: Table = Table { grantee: Grantee::Role, field: "role", new_field: "new_role", noun: "Dynamic Role" };

/// `DynamicUserAPI`.
pub const USERS: Table = Table { grantee: Grantee::User, field: "user", new_field: "new_user", noun: "Dynamic User" };

impl Table {
    /// The create answer's text.
    ///
    /// ```
    /// assert_eq!(admin::grants::ROLES.created(), "Dynamic Role created successfully");
    /// assert_eq!(admin::grants::USERS.updated(), "Dynamic User updated successfully");
    /// assert_eq!(admin::grants::ROLES.deleted(), "Dynamic Role successfully deleted");
    /// ```
    pub fn created(&self) -> String {
        format!("{} created successfully", self.noun)
    }

    /// The re-point answer's text.
    pub fn updated(&self) -> String {
        format!("{} updated successfully", self.noun)
    }

    /// The revoke answer's text.
    pub fn deleted(&self) -> String {
        format!("{} successfully deleted", self.noun)
    }
}

/// The serializers' `CharField(required=True)`: trimmed, neither null nor
/// blank, any length.
const TEXT: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// Django's own message for a missing field.
///
/// ```
/// assert_eq!(admin::grants::missing("new_role"), "new_role field must not be left blank.");
/// ```
pub fn missing(field: &str) -> String {
    format!("{field} field must not be left blank.")
}

/// Field `field` of `body` as the serializers read it: the trimmed text, or
/// its error added to `errors` (Django's own text when it is missing).
pub fn text(body: &Body, field: &str, errors: &mut Errors) -> Option<String> {
    match body.char(field, &TEXT, true) {
        Ok(value) => value,
        Err(e) if e == REQUIRED => {
            errors.add(field, missing(field));
            None
        }
        Err(e) => {
            errors.add(field, e);
            None
        }
    }
}

/// The body as an object with only `allowed` keys, else the serializer's
/// 400: the shape error, then every unknown key (the project's strict
/// serializers), each under `message`.
pub fn checked_body(body: &Body, allowed: &[&str]) -> Result<(), Errors> {
    match body.shape_errors().or_else(|| body.unknown_fields(allowed)) {
        Some(errors) => Err(errors),
        None => Ok(()),
    }
}

/// The active account a body names by muid or email: Django's
/// `User.objects.filter(Q(muid=value) | Q(email=value)).first()`, compared
/// as the columns' collation compares, the lowest id first.
///
/// # Errors
/// A failed query.
pub async fn account(conn: &mut MySqlConnection, value: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(concat!(
        "SELECT u.id FROM `user` u WHERE (u.muid = ? OR u.email = ?) AND ",
        platform::active_user!(),
        " ORDER BY u.id LIMIT 1"
    ))
    .bind(value)
    .bind(value)
    .fetch_optional(conn)
    .await
}

/// Where a refused write's text goes: under the body field that named the
/// role or the account, or (`None`) in `general`/`non_field_errors`, as
/// Django raised it.
///
/// ```
/// use admin::grants::{refused_field, ROLES};
/// use platform::capability::{Grantee, Refusal};
/// assert_eq!(refused_field(&Refusal::UnknownRole, "role"), Some("role"));
/// assert_eq!(refused_field(&Refusal::LearnerRole("Student".into()), "new_role"), Some("new_role"));
/// assert_eq!(refused_field(&Refusal::UnknownType, "role"), Some("type"));
/// assert_eq!(refused_field(&Refusal::Exists(ROLES.grantee), "role"), None);
/// assert_eq!(refused_field(&Refusal::NoGrant(Grantee::User), "new_user"), None);
/// ```
pub fn refused_field<'f>(refusal: &Refusal, field: &'f str) -> Option<&'f str> {
    match refusal {
        Refusal::UnknownType => Some("type"),
        Refusal::UnknownRole | Refusal::UnknownUser | Refusal::LearnerRole(_) => Some(field),
        Refusal::NoGrant(_) | Refusal::Exists(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: &serde_json::Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    #[test]
    fn text_reads_a_char_field_with_djangos_missing_message() {
        let b = body(&json!({"type": "  Campus ", "role": "", "user": null, "n": 5, "f": false}));
        let mut e = Errors::default();
        assert_eq!(text(&b, "type", &mut e), Some("Campus".into()));
        assert_eq!(text(&b, "n", &mut e), Some("5".into()));
        assert!(e.is_empty());
        assert_eq!(text(&b, "role", &mut e), None);
        assert_eq!(text(&b, "user", &mut e), None);
        assert_eq!(text(&b, "new_role", &mut e), None);
        assert_eq!(text(&b, "f", &mut e), None);
        assert_eq!(
            serde_json::Value::Object(e.0),
            json!({
                "role": ["This field may not be blank."],
                "user": ["This field may not be null."],
                "new_role": ["new_role field must not be left blank."],
                "f": ["Not a valid string."],
            })
        );
    }

    #[test]
    fn checked_body_refuses_other_shapes_then_unknown_keys() {
        assert!(checked_body(&body(&json!({"type": "x", "role": "y"})), &["type", "role"]).is_ok());
        let e = checked_body(&body(&json!({"type": "x", "is_admin": true})), &["type", "role"]).unwrap_err();
        assert_eq!(serde_json::Value::Object(e.0), json!({"is_admin": ["Unknown field."]}));
        let mut h = axum::http::HeaderMap::new();
        h.insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
        let list = Body::parse(&h, b"[1]").unwrap();
        let e = checked_body(&list, &["type"]).unwrap_err();
        assert_eq!(
            serde_json::Value::Object(e.0),
            json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]})
        );
    }

    #[test]
    fn the_tables_differ_only_in_names() {
        assert_eq!((ROLES.grantee, ROLES.field, ROLES.new_field), (Grantee::Role, "role", "new_role"));
        assert_eq!((USERS.grantee, USERS.field, USERS.new_field), (Grantee::User, "user", "new_user"));
        assert_eq!(USERS.created(), "Dynamic User created successfully");
        assert_eq!(ROLES.updated(), "Dynamic Role updated successfully");
        assert_eq!(USERS.deleted(), "Dynamic User successfully deleted");
    }
}
