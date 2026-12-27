//! Affiliations, the university or board a college belongs to: Django's
//! `api/dashboard/affiliation/` (`AffiliationCRUDAPI`) and the
//! organisation module's affiliation routes
//! (`AffiliationGetPostUpdateDeleteAPI`, `AffiliationListAPI`). One
//! implementation serves both route sets; [`Set`] holds what they answer
//! differently. Every route needs its `organisation.*` action (Admins).
//!
//! - A title is trimmed and 1 to 75 characters. A title another affiliation
//!   holds, compared folded, is refused with [`TAKEN`] (W3-ROL-17: the
//!   dashboard set took duplicates; W3-ORG-14: the organisation set's edit
//!   found the row itself and refused an unchanged title).
//! - Messages name the saved title (W3-ROL-17: the create messages echoed
//!   the raw body).
//! - A delete is refused while an organisation uses the affiliation
//!   ([ADR 0023](../../../../docs/adr/0023-location-delete-refused-while-in-use.md);
//!   W3-ROL-3, W3-ORG-8: Django deleted every organisation under it).
//! - Each change writes an audit row in its transaction (W3-ROL-23, W3-ORG-26).
//! - The dashboard list is for Admins only (W3-ROL-16). `affiliation/list/`
//!   is ordered by title, then id (W3-ORG-17).
//! - The method and path pairs Django could not serve answer 405 (W3-ROL-1,
//!   W3-ORG-1).

pub mod read;
pub mod write;

use axum::Router;
use axum::routing::{get, put};
use serde_json::{Value, json};

use crate::{ORGANISATION, OrgsState};

/// An unknown id (both sets' delete, the dashboard set's edit).
pub const UNKNOWN: &str = "Invalid affiliation id";
/// An unknown id on the organisation set's edit.
pub const UNKNOWN_ORG_EDIT: &str = "Invalid affiliation";
/// A title another affiliation holds (`AffiliationCreateUpdateSerializer`).
pub const TAKEN: &str = "Affiliation already exist";

/// The route set a request came in on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// `dashboard/affiliation/`.
    Dashboard,
    /// `dashboard/organisation/institutes/org/affiliation/`.
    Organisation,
}

impl Set {
    /// The create message for `title`.
    ///
    /// ```
    /// use orgs::affiliation::Set;
    /// assert_eq!(Set::Dashboard.created("KTU"), "KTU Affiliation created successfully");
    /// assert_eq!(Set::Organisation.created("KTU"), "KTU added successfully");
    /// ```
    pub fn created(self, title: &str) -> String {
        match self {
            Self::Dashboard => format!("{title} Affiliation created successfully"),
            Self::Organisation => format!("{title} added successfully"),
        }
    }

    /// The create answer's `response`: the dashboard set's serializer data.
    ///
    /// ```
    /// use orgs::affiliation::Set;
    /// assert_eq!(Set::Dashboard.created_response("KTU"), serde_json::json!({"title": "KTU"}));
    /// assert_eq!(Set::Organisation.created_response("KTU"), serde_json::json!({}));
    /// ```
    pub fn created_response(self, title: &str) -> Value {
        match self {
            Self::Dashboard => json!({"title": title}),
            Self::Organisation => json!({}),
        }
    }

    /// The edit's refusal of an unknown id.
    ///
    /// ```
    /// use orgs::affiliation::Set;
    /// assert_eq!(Set::Dashboard.unknown_edit(), "Invalid affiliation id");
    /// assert_eq!(Set::Organisation.unknown_edit(), "Invalid affiliation");
    /// ```
    pub const fn unknown_edit(self) -> &'static str {
        match self {
            Self::Dashboard => UNKNOWN,
            Self::Organisation => UNKNOWN_ORG_EDIT,
        }
    }
}

/// The edit message.
///
/// ```
/// assert_eq!(orgs::affiliation::edited("KTU"), "KTU Edited Successfully");
/// ```
pub fn edited(title: &str) -> String {
    format!("{title} Edited Successfully")
}

/// The delete message.
///
/// ```
/// assert_eq!(orgs::affiliation::deleted("KTU"), "KTU Deleted Successfully");
/// ```
pub fn deleted(title: &str) -> String {
    format!("{title} Deleted Successfully")
}

/// Both route sets.
pub fn router() -> Router<OrgsState> {
    const A: &str = "/api/v1/dashboard/affiliation";
    let org = format!("{ORGANISATION}/institutes/org/affiliation");
    let options = || get(read::options).post(write::org_create);
    let one = || put(write::org_edit).delete(write::delete);
    Router::new()
        .route(&format!("{A}/"), get(read::list).post(write::dashboard_create))
        .route(&format!("{A}/{{affiliation_id}}/"), put(write::dashboard_edit).delete(write::delete))
        .route(&format!("{ORGANISATION}/affiliation/list/"), get(read::names))
        .route(&format!("{org}/show/"), options())
        .route(&format!("{org}/create/"), options())
        .route(&format!("{org}/edit/{{affiliation_id}}/"), one())
        .route(&format!("{org}/delete/{{affiliation_id}}/"), one())
}
