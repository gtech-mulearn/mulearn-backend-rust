//! Meetings: scheduling, editing and deleting one ([`write`], its body in
//! [`fields`] and [`plan`]), one meeting ([`info`]), the three feeds
//! ([`feeds`], their rows in [`rows`]) and attendance ([`attend`]), with the
//! time rules in [`time`]. Django's `LearningCircleMeetingView`,
//! `LearningCircleMeetingInfoAPI`, `LearningCircleMeetingListView`,
//! `LearningCircleMeetingListAPI`, `LearningCircleMeetingPublicListView`,
//! `LearningCircleRSVPAPI` and `LearningCircleJoinAPI` (views:253-590,
//! :974-1083).
//!
//! `LearningCircleMeetingView` is mounted on three paths: `create/` serves
//! POST only, `edit/` and `delete/` PUT and DELETE only; the other pairs
//! always failed with a 500 TypeError and answer 405 here (W4-LC-1).
//! `meeting/join/` and `meeting/leave/` both join (POST) and leave
//! (DELETE), as in Django.

pub mod attend;
pub mod feeds;
pub mod fields;
pub mod info;
pub mod plan;
pub mod rows;
pub mod time;
pub mod write;

use axum::Router;
use axum::routing::{get, post, put};

use crate::{CirclesState, PREFIX};

/// Every meeting route.
pub fn router() -> Router<CirclesState> {
    let p = PREFIX;
    let mut r = Router::new()
        .route(&format!("{p}/meeting/create/{{circle_id}}/"), post(write::create))
        .route(&format!("{p}/meeting/info/{{meet_id}}/"), get(info::info))
        .route(&format!("{p}/meeting/list/"), get(feeds::mine))
        .route(&format!("{p}/meeting/list/{{circle_id}}/"), get(feeds::circle))
        .route(&format!("{p}/meeting/list-public/"), get(feeds::public))
        .route(&format!("{p}/meeting/rsvp/{{meet_id}}/"), post(attend::rsvp).delete(attend::unrsvp));
    for path in ["edit", "delete"] {
        r = r.route(&format!("{p}/meeting/{path}/{{meet_id}}/"), put(write::edit).delete(write::delete));
    }
    for path in ["join", "leave"] {
        r = r.route(&format!("{p}/meeting/{path}/{{meet_id}}/"), post(attend::join).delete(attend::leave));
    }
    r
}
