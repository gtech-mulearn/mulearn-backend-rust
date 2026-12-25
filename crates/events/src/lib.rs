//! Events: the one visibility rule and the public event reads.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `public/events/` | GET | public, a login widens what is shown | [`public`] |
//! | `public/events/featured/` | GET | same | [`public`] |
//! | `public/events/{id}/` | GET | same | [`public`], [`detail`] |
//!
//! [`visibility`] is shared with the calendars (ADR 0030).
#![forbid(unsafe_code)]

pub mod connections;
pub mod dash;
pub mod detail;
pub mod filters;
pub mod public;
pub mod rows;
pub mod visibility;

use axum::Router;
use axum::routing::{delete, get, patch, post};
use platform::Core;

/// State of the event routes.
#[derive(Clone)]
pub struct EventsState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(EventsState);

/// Every event route.
pub fn router(state: EventsState) -> Router {
    Router::new()
        .route("/api/v1/public/events/", get(public::list))
        .route("/api/v1/public/events/featured/", get(public::featured))
        .route("/api/v1/public/events/{id}/", get(public::detail))
        .merge(dashboard())
        .with_state(state)
}

/// The dashboard routes, `api/v1/dashboard/events/` (`urls.py`): statics
/// before parameters, in Django's order. Methods Django does not serve
/// answer 405.
fn dashboard() -> Router<EventsState> {
    use dash::{
        analytics, browse, calendar, collab, invitable, invites, manage, meta, organizer, owners, review, scoped, view,
    };
    let at = |path: &str| format!("{}/{path}", dash::BASE);
    Router::new()
        .route(&at("meta/categories/"), get(meta::categories))
        .route(&at("meta/organizer-options/"), get(organizer::options))
        .route(&at("meta/collaboration-targets/"), get(invitable::targets))
        .route(&at("meta/event-type-scope/"), get(meta::types_scopes))
        .route(&at("meta/linkable-events/"), get(meta::linkable))
        .route(&at("ig/cluster/{cluster}/"), get(scoped::cluster))
        .route(&at("ig/{id}/"), get(scoped::ig))
        .route(&at("campus/{id}/"), get(scoped::campus))
        .route(&at("campus-ig/{id}/"), get(scoped::campus_ig))
        .route(&at("company/{id}/"), get(scoped::company))
        .route(&at("admin/"), get(review::admin::list))
        .route(&at("admin/{id}/approve/"), post(review::admin::approve_event))
        .route(&at("admin/{id}/reject/"), post(review::admin::reject_event))
        .route(&at("admin/{id}/feature/"), patch(review::admin::feature))
        .route(&at("mentor/{id}/approve/"), post(review::tiers::mentor_approve))
        .route(&at("mentor/{id}/reject/"), post(review::tiers::mentor_reject))
        .route(&at("campus/{id}/approve/"), post(review::tiers::campus_approve))
        .route(&at("campus/{id}/reject/"), post(review::tiers::campus_reject))
        .route(&at("company/{id}/approve/"), post(review::tiers::company_approve))
        .route(&at("company/{id}/reject/"), post(review::tiers::company_reject))
        .route(&at("manage/"), get(manage::list::list).post(manage::create::create))
        .route(&at("manage/{id}/publish/"), post(manage::publish::publish))
        .route(&at("manage/{id}/co-owners/"), get(owners::list).post(owners::add))
        .route(&at("manage/{id}/co-owners/{co_owner_id}/"), delete(owners::remove))
        .route(&at("manage/{id}/collaborators/"), get(collab::list).post(collab::invite))
        .route(&at("manage/{id}/collaborators/{cid}/accept/"), post(collab::answer::accept))
        .route(&at("manage/{id}/collaborators/{cid}/reject/"), post(collab::answer::reject))
        .route(&at("manage/{id}/collaborators/{cid}/"), delete(collab::remove))
        .route(&at("manage/{id}/analytics/"), get(analytics::analytics))
        .route(&at("my-invites/"), get(invites::my_invites))
        .route(
            &at("manage/{id}/"),
            get(manage::edit::detail).put(manage::edit::put).patch(manage::edit::patch).delete(manage::edit::cancel),
        )
        .route(&at("calendar/"), get(calendar::calendar))
        .route(&at("featured/"), get(browse::featured))
        .route(&at("is-featured/"), get(browse::featured))
        .route(&at("{id}/interest/"), post(view::interest).delete(view::uninterest))
        .route(&at("{id}/"), get(view::detail))
        .route(&at(""), get(browse::list))
}
