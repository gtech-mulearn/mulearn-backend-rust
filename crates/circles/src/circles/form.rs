//! The circle body (`LearningCircleCreateEditSerialzier`, ser:49-105):
//! `ig`, `org`, `title` and `description`, all required on create and
//! partial on edit, with DRF's messages in that order.
//!
//! What changed (W4-LC-15, owner decision A-Q1; W4-LC-3):
//! - `ig` must be an active interest group; another reads as an unknown
//!   key, as Django words it.
//! - `org` must be an organisation the caller holds a verified link to.
//! - On edit, an `ig` or `org` equal to the stored one is not checked
//!   again, so existing circles keep what they have.
//! - `description` is at most 1000 characters, the column's width.

use platform::form::{Body, CharSpec, Errors, no_such_pk, pk_text};
use sqlx::MySqlPool;

use crate::access::Circle;

/// An organisation the caller is not a verified member of.
pub const NOT_VERIFIED: &str = "You can only place a circle in an organization you are a verified member of.";

/// `title`: the model's 100 characters.
pub const TITLE: CharSpec = CharSpec::text(100);
/// `description`: required, at most the column's 1000 characters.
pub const DESCRIPTION: CharSpec = CharSpec::text(1000);

/// The fields a valid body sets (all of them on create).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    /// The interest group.
    pub ig: Option<String>,
    /// The organisation.
    pub org: Option<String>,
    /// The title.
    pub title: Option<String>,
    /// The description.
    pub description: Option<String>,
}

/// Reads and checks `body` for `user`: a create when `stored` is `None`,
/// else a partial edit of `stored`.
///
/// # Errors
/// A query fails (the field errors are the inner `Err`).
pub async fn read(
    pool: &MySqlPool,
    body: &Body,
    user: &str,
    stored: Option<&Circle>,
) -> sqlx::Result<Result<Fields, Errors>> {
    if let Some(e) = body.shape_errors() {
        return Ok(Err(e));
    }
    let required = stored.is_none();
    let mut errors = Errors::default();
    let mut out = Fields::default();
    match key(body, "ig", required) {
        Err(e) => errors.add("ig", e),
        Ok(Some(ig)) if stored.is_some_and(|c| c.ig_id == ig) => out.ig = Some(ig),
        Ok(Some(ig)) => {
            if active_ig(pool, &ig).await? {
                out.ig = Some(ig);
            } else {
                errors.add("ig", no_such_pk(&ig));
            }
        }
        Ok(None) => {}
    }
    match key(body, "org", required) {
        Err(e) => errors.add("org", e),
        Ok(Some(org)) if stored.is_some_and(|c| c.org_id.as_deref() == Some(org.as_str())) => out.org = Some(org),
        Ok(Some(org)) => match org_standing(pool, &org, user).await? {
            None => errors.add("org", no_such_pk(&org)),
            Some(false) => errors.add("org", NOT_VERIFIED),
            Some(true) => out.org = Some(org),
        },
        Ok(None) => {}
    }
    match body.char("title", &TITLE, required) {
        Ok(v) => out.title = v,
        Err(e) => errors.add("title", e),
    }
    match body.char("description", &DESCRIPTION, required) {
        Ok(v) => out.description = v,
        Err(e) => errors.add("description", e),
    }
    Ok(if errors.is_empty() { Ok(out) } else { Err(errors) })
}

/// A `PrimaryKeyRelatedField(required=..)` value: missing is `REQUIRED`
/// when required, else nothing; null and the wrong type are DRF's
/// messages.
///
/// ```
/// use circles::circles::form::key;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = Body::from_json(json!({"ig": "g1", "org": null}).as_object().unwrap().clone());
/// assert_eq!(key(&body, "ig", true), Ok(Some("g1".into())));
/// assert_eq!(key(&body, "org", true), Err("This field may not be null.".into()));
/// assert_eq!(key(&body, "x", true), Err("This field is required.".into()));
/// assert_eq!(key(&body, "x", false), Ok(None));
/// ```
///
/// # Errors
/// The field's message.
pub fn key(body: &Body, name: &str, required: bool) -> Result<Option<String>, String> {
    match body.get(name) {
        None if required => Err(platform::form::REQUIRED.to_owned()),
        None => Ok(None),
        Some(v) => pk_text(v, false),
    }
}

/// Whether `ig` names an active interest group.
async fn active_ig(pool: &MySqlPool, ig: &str) -> sqlx::Result<bool> {
    let found: Option<i32> = sqlx::query_scalar("SELECT 1 FROM interest_group WHERE id = ? AND status = 'active'")
        .bind(ig)
        .fetch_optional(pool)
        .await?;
    Ok(found.is_some())
}

/// `None` when `org` is no organisation, else whether `user` holds a
/// verified link to it.
async fn org_standing(pool: &MySqlPool, org: &str, user: &str) -> sqlx::Result<Option<bool>> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_organization_link l WHERE l.org_id = o.id AND l.user_id = ? \
         AND l.verified = 1) FROM organization o WHERE o.id = ?",
    )
    .bind(user)
    .bind(org)
    .fetch_optional(pool)
    .await
}
