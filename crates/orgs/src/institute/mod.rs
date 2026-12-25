//! Organisation records: Django's `InstitutionAPI` (the public lists),
//! `InstitutionCSVAPI`, `InstitutionDetailsAPI`, `InstitutionPrefillAPI` and
//! `InstitutionPostUpdateDeleteAPI`, under `dashboard/organisation/institutes/`.
//!
//! - [`list`]: the public lists by type (and district), and the Admins' CSV.
//! - [`detail`]: one organisation by code, as `info/` and `prefill/` show it.
//! - [`write`]: create and edit, with the `college` row and Discord's
//!   community messages; [`input`] checks their body.
//! - [`remove`]: a delete, refused while anything uses the organisation.
//!
//! Every read joins the affiliation and the location chain with `LEFT JOIN`,
//! so an organisation without a district is listed with empty location
//! fields: Django counted it and never listed it (its model calls the
//! district required; the column allows `NULL`).
//!
//! Django serves an edit and a delete on both paths of the pair, so
//! `DELETE edit/{org_code}/` and `PUT delete/{org_code}/` answer as their
//! twins; the methods it always failed on answer 405 (W3-ORG-1).

pub mod detail;
pub mod input;
pub mod list;
pub mod remove;
pub mod write;

use axum::Router;
use axum::routing::{delete, get, post, put};

use crate::{ORGANISATION, OrgsState};

/// `organization o` with its affiliation `a` and its district `d`, zone `z`,
/// state `s` and country `c`.
macro_rules! located {
    () => {
        "FROM organization o LEFT JOIN org_affiliation a ON a.id = o.affiliation_id
           LEFT JOIN district d ON d.id = o.district_id LEFT JOIN zone z ON z.id = d.zone_id
           LEFT JOIN state s ON s.id = z.state_id LEFT JOIN country c ON c.id = s.country_id"
    };
}
pub(crate) use located;

/// An unknown code on an edit or a prefill (Django's edit text).
pub const UNKNOWN_CODE: &str = "Invalid organization code";

/// Every `institutes/` route.
pub fn router() -> Router<OrgsState> {
    let i = format!("{ORGANISATION}/institutes");
    Router::new()
        .route(&format!("{i}/create/"), post(write::create))
        .route(&format!("{i}/edit/{{org_code}}/"), put(write::edit).delete(remove::delete))
        .route(&format!("{i}/delete/{{org_code}}/"), delete(remove::delete).put(write::edit))
        .route(&format!("{i}/info/{{org_code}}/"), get(detail::info))
        .route(&format!("{i}/prefill/{{org_code}}/"), get(detail::prefill))
        .route(&format!("{i}/{{org_type}}/"), get(list::public))
        .route(&format!("{i}/{{org_type}}/csv/"), get(list::csv))
        .route(&format!("{i}/{{org_type}}/{{district_id}}/"), get(list::public_in_district))
}
